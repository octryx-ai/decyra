#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_INCREMENTAL=0
cargo fmt --all --check
cargo fmt --manifest-path runtime/Cargo.toml --all --check
bash scripts/check-faucet.sh
cargo clippy --locked --workspace --all-targets --features decyra-processor/native-units -- -D warnings
cargo nextest run --locked --workspace --features decyra-processor/native-units
(cd runtime && cargo nextest run --locked --workspace --all-features)
python3 -B scripts/check-release.py
cargo deny --config deny.toml --manifest-path crates/processor/Cargo.toml --features native-units --locked check
cargo deny --all-features --locked check
