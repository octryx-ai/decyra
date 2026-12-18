"""Scan standalone release inputs without exposing matched values."""
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
EXCLUDED = {".git", "target", "dist"}
FILES = {
    ".github/workflows/ci.yml",
    ".gitignore", "LICENSE", "README.md", "plugins/README.md", "Cargo.toml", "Cargo.lock",
    "clippy.toml", "deny.toml", "rust-toolchain.toml", "runtime/Cargo.toml", "runtime/Cargo.lock",
    "runtime/crates/calc/src/native/catalogue.json", "scripts/add-plugins.sh",
    "scripts/build-release.sh", "scripts/check.sh", "scripts/check-faucet.sh",
    "scripts/check-release.py", "scripts/smoke.py",
}
CRATE = re.compile(r"(?:crates|modules|runtime/crates)/[a-z0-9_-]+/(?:Cargo\.toml|(?:src|tests)/[a-zA-Z0-9_/-]+\.rs)")
WIT = re.compile(r"modules/wasm/wit/(?:plugin/)?[a-z_-]+\.wit")
LOCAL = re.compile(rb"/(?:users|home|volumes|private/tmp|var/folders)/|[a-z]:\\users\\", re.I)
PATTERNS = [
    rb"-----BEGIN (?:[A-Z0-9]+ )?PRIVATE KEY-----",
    rb"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
    rb"arn:aws:[^:\s]+:[^:\s]*:[0-9]{12}:",
    rb"https?://[\w.-]+:[^/\s]{3,60}@",
]
CONFIG = re.compile(
    rb"""(?ix)
    (?: \bserver:[ \t]*[\w.-]+(?:\\n|\r?\n)[\\\s]*[\w-]+[ \t]*:
      | ["']server["']\s*:\s*["'][\w.-]+["']\s*[,}]
      | \bDECYRA_(?:PULL_CLIENT_SECRET|ADMIN_TOKEN|WORKBENCH_TOKEN|PULL_URL)=[\w:/.-]+
    )
    """
)
FLAGS = ["--redact", "--no-banner", "--ignore-gitleaks-allow"]


def markers():
    path = os.environ.get("RELEASE_BLOCKLIST")
    if not path:
        raise SystemExit("Set RELEASE_BLOCKLIST to a file outside the source tree")
    file = Path(path).resolve(strict=True)
    if file.is_relative_to(ROOT):
        raise SystemExit("Keep the blocklist outside the source tree")
    return [v.strip().lower() for v in file.read_bytes().splitlines() if v.strip()]


def inspect(data, label, terms):
    lower = data.lower()
    if LOCAL.search(data) or any(v in lower for v in terms):
        raise SystemExit(f"Restricted marker in {label}")
    if CONFIG.search(data):
        raise SystemExit(f"Embedded server configuration in {label}")
    if any(re.search(pattern, data) for pattern in PATTERNS):
        raise SystemExit(f"Credential pattern in {label}")


def sources(terms):
    total = 0
    for item in ROOT.iterdir():
        if item.is_symlink():
            raise SystemExit("Unexpected link in release sources")
        if item.name in EXCLUDED:
            continue
        for p in [item, *item.rglob("*")]:
            if p.is_symlink() or p.name.startswith(("._", ".env")):
                raise SystemExit("Unexpected file in release sources")
            rel = p.relative_to(ROOT).as_posix()
            inspect(os.fsencode(rel), "source path", terms)
            if p.is_dir():
                continue
            if not p.is_file() or not (rel in FILES or CRATE.fullmatch(rel) or WIT.fullmatch(rel)):
                raise SystemExit("Unapproved file or configuration in release sources")
            data = p.read_bytes()
            if b"\0" in data:
                raise SystemExit("Binary content in release sources")
            data.decode("utf-8")
            inspect(data, rel, terms)
            total += 1
    print(f"{total} source files checked")


def scan(*args, data=None):
    subprocess.run(["gitleaks", *args, *FLAGS], check=True, input=data)


def main():
    terms = markers()
    if not terms:
        raise SystemExit("Empty release blocklist")
    sources(terms)
    scan("dir", str(ROOT))
    if (ROOT / ".git").exists():
        scan("git", "--log-opts=--all", str(ROOT))
    if len(sys.argv) == 2:
        data = Path(sys.argv[1]).read_bytes()
        inspect(data, "executable", terms)
        # Keep string boundaries separate. Joining unrelated symbols can invent a key assignment.
        strings = re.findall(rb"[ -~\r\n\t]{6,}", data)
        scan("stdin", data=b"\n---\n".join(strings))
        print("Executable checked")


if __name__ == "__main__":
    main()
