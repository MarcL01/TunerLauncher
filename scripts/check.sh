#!/usr/bin/env bash
# Runs every check that CI runs. Use this before pushing.
set -euo pipefail

cd "$(dirname "$0")/.."

step() {
    echo
    echo "==> $*"
}

step "Formatting"
cargo fmt --all --check

step "Lints"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "Tests"
cargo test --workspace --locked

step "Dependency licenses and sources"
cargo deny --locked check licenses bans sources

step "Repository hygiene"
scripts/check-repo-hygiene.sh

echo
echo "All checks passed."
