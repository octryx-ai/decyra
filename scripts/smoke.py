"""Run an isolated HTTP echo test using only a synthetic example."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time
import tempfile
import urllib.error
import urllib.request
import uuid

binary = Path(sys.argv[1]).resolve(strict=True)
work = tempfile.TemporaryDirectory()
bundle = Path(work.name) / "source"
(bundle / "streams").mkdir(parents=True)
# The compiler requires a project name. Generate it only for this invocation.
(bundle / "server.yaml").write_text(json.dumps({"server": "test-" + uuid.uuid4().hex}))
(bundle / "streams/echo.yaml").write_text(
    'input:\n  http: POST /echo\npipeline:\n  steps:\n    - respond: {body: "${event}"}\n'
)
with socket.socket() as probe:
    probe.bind(("127.0.0.1", 0))
    port = probe.getsockname()[1]
address = f"127.0.0.1:{port}"
if sys.platform == "darwin":
    status = subprocess.run(["lsof", "-nP", f"-iTCP:{port}", "-sTCP:LISTEN"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if status.returncode != 1:
        raise SystemExit("Port unavailable")

env = {"PATH": os.environ["PATH"], "DECYRA_LISTEN": address, "DECYRA_BUNDLE": str(bundle)}
output = Path(work.name) / "bundle"
env["DECYRA_CACHE_DIR"] = str(Path(work.name) / "cache")
subprocess.run([binary, "check"], env=env, check=True)
subprocess.run([binary, "compile", output], env=env, check=True)
env["DECYRA_BUNDLE"] = str(output)
server = subprocess.Popen([binary], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
url = f"http://{address}"
try:
    for _ in range(120):
        if server.poll() is not None:
            raise SystemExit("Server exited before readiness")
        try:
            with client.open(url + "/_decyra/ready", timeout=1) as response:
                if response.status == 204:
                    break
        except urllib.error.URLError:
            time.sleep(0.1)
    else:
        raise SystemExit("Readiness timed out")
    payload = {"message": "hello", "items": [1, 2, 3]}
    request = urllib.request.Request(url + "/echo", json.dumps(payload).encode(),
                                     {"Content-Type": "application/json"})
    with client.open(request, timeout=3) as response:
        if response.status != 200 or json.load(response) != payload:
            raise SystemExit("Unexpected echo response")
    print("HTTP readiness and echo passed")
finally:
    if server.poll() is None:
        server.terminate()
        try:
            server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
