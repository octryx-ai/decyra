#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

graph() {
  cargo tree --locked --prefix none --edges normal,build "$@"
}

without_connectors() {
  if grep -Eq '^(chrono |decyra-module-faucet |faucet-)' <<<"$1"; then
    echo "Unexpected dependency in the default build" >&2
    exit 1
  fi
}

workspace=$(graph)
without_connectors "$workspace"
processor=$(graph -p decyra-processor)
without_connectors "$processor"
native=$(graph -p decyra-processor --features native-units)
without_connectors "$native"
for feature in faucet faucet-kafka faucet-s3; do
  deps=$(graph -p decyra-processor --features "$feature")
  grep -q '^decyra-module-faucet ' <<<"$deps"
  grep -q '^faucet-source-file ' <<<"$deps"
  grep -q '^faucet-sink-jsonl ' <<<"$deps"
  if [[ "$feature" != faucet ]]; then
    grep -q "^faucet-source-${feature#faucet-} " <<<"$deps"
  fi
done
echo "Default and native builds exclude Faucet and chrono. Optional connectors resolved."
