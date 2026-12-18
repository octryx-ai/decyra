# Decyra

Decyra runs HTTP APIs, queue workers and scheduled jobs from declarative bundles.
The processor includes the native calculation adapter and a scripting runtime
for existing server pipelines. The standalone Unit editor has a separate release.

## Local example

Use the pinned Rust toolchain, a C/C++ toolchain, CMake, pkg-config and Python 3.
The Git dependencies are pinned to revisions in Cargo.lock.

```sh
cargo build --locked --release -p decyra-processor --features native-units
bin="${CARGO_TARGET_DIR:-target}/release/decyra"
python3 -B scripts/smoke.py "$bin"
```

The test validates and compiles the example, runs a loopback server on an
available port, checks readiness, submits a synthetic request and stops the server.
Only load bundles from trusted sources. Set DECYRA_LISTEN explicitly before serving.

## Repository layout

- `crates/` contains the processor, scheduler, SDK and storage support.
- `modules/` contains the built-in processing blocks and plugin host.
- `runtime/` contains the server-compatible compiler and value adapters.
- `scripts/smoke.py` creates a temporary synthetic HTTP example.

## Release checks

Use cargo-nextest, cargo-deny and Gitleaks. Set RELEASE_BLOCKLIST to an external
file containing one restricted marker per line. Keep it outside this repository.
Run `bash scripts/check.sh` and `bash scripts/build-release.sh` before distribution.
The build script stages a locally signed executable on macOS. A successful build
does not replace dependency review. No production configuration, models, recordings
or deployment credentials belong in this repository.

## Optional connectors

The standard processor and native build omit Faucet and chrono. If an existing
bundle uses the `etl` node or the `faucet` trigger, add `--features faucet` to the
processor build for file input and JSONL output. Use `faucet-kafka` or `faucet-s3`
for additional inputs. Both include the base connectors. S3 artifact storage
works independently.

The optional connectors still depend on chrono (RUSTSEC-2026-0543).
The full workspace check reports this advisory separately from the processor
check. Production integration tests run separately.

Licensed under Apache-2.0.

## Network access

Use a loopback listener for local development. On a non-loopback listener
administrative requests require a bearer token. Set DECYRA_ADMIN_TOKEN or
bind DECYRA_ADMIN_LISTEN to a loopback address for local administration.
Set a token even on loopback when forwarding requests through a proxy.
Health and readiness probes remain available without authentication.
An enabled workbench requires a nonblank DECYRA_WORKBENCH_TOKEN.
