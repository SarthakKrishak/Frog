#!/usr/bin/env bash
# Builds the app and its tests together, then runs the tests. Usage: tools/dev.sh
cd "$(dirname "$0")/.." || exit 1
cargo build --profile fast --bins --tests --message-format short 2>&1 | grep -vE '^\s*(Compiling|Finished)' | head -60
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
cargo test --profile fast -q 2>&1 | grep -E 'panicked|FAILED|error|^test result|left:|right:'
