#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(pwd -P)
sysroot=$(rustc --print sysroot)
target=${CARGO_TARGET_DIR:-target}
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$root=/src"$'\x1f'"--remap-path-prefix=$sysroot=/rust"$'\x1f'"--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"$'\x1f'"--remap-path-prefix=$target=/target"$'\x1f'"--remap-path-prefix=$HOME=/build"$'\x1f'"--remap-path-prefix=/private/tmp=/tmp"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=/build -ffile-prefix-map=/private/tmp=/tmp"
export CXXFLAGS="${CXXFLAGS:-} -ffile-prefix-map=$HOME=/build -ffile-prefix-map=/private/tmp=/tmp"
unset DECYRA_UNIT_COMMIT
cargo build --release --locked -p decyra-processor --features native-units --bin decyra

bin="$target/release/decyra"
stage=$(mktemp -d)
trap 'rm -f "$stage/decyra"; rmdir "$stage"' EXIT
if [[ $(uname -s) == Darwin ]]; then
  strip -S -x -o "$stage/decyra" "$bin"
  codesign --force --sign - "$stage/decyra"
  codesign --verify "$stage/decyra"
else
  install -m755 "$bin" "$stage/decyra"
fi
python3 -B scripts/smoke.py "$stage/decyra"
python3 -B scripts/check-release.py "$stage/decyra"
mkdir -p "$target/verified"
install -m755 "$stage/decyra" "$target/verified/decyra"
