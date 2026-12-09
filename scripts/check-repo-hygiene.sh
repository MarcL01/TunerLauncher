#!/usr/bin/env bash
# Repository hygiene checks that cargo-deny does not cover:
#
#   1. Both license files exist.
#   2. Every crate in the workspace is licensed "MIT OR Apache-2.0".
#   3. No file in the repository is a Windows binary or installer container.
#      Vendor installers (and anything extracted from them) must never be
#      committed; see README.md.
set -euo pipefail

cd "$(dirname "$0")/.."
failures=0

fail() {
    echo "error: $*" >&2
    failures=$((failures + 1))
}

# 1. License files.
for license_file in LICENSE-MIT LICENSE-APACHE; do
    [[ -f "$license_file" ]] || fail "missing $license_file"
done

# 2. Crate license fields.
grep -q '^license = "MIT OR Apache-2.0"$' Cargo.toml ||
    fail 'workspace Cargo.toml must set license = "MIT OR Apache-2.0"'

while IFS= read -r manifest; do
    [[ "$manifest" == "Cargo.toml" ]] && continue
    grep -q '^\[package\]' "$manifest" || continue
    grep -Eq '^license(\.workspace = true| = "MIT OR Apache-2.0")$' "$manifest" ||
        fail "$manifest must use license.workspace = true"
done < <(git ls-files --cached --others --exclude-standard -- '*Cargo.toml')

# 3. Binary / installer signatures in tracked or about-to-be-tracked files.
#    Leading bytes, as hex, of the formats we must never commit.
signatures=(
    "4d5a"              # MZ: PE executables and DLLs
    "d0cf11e0a1b11ae1"  # OLE compound file: MSI, MSP
    "4d534346"          # MSCF: cabinet
    "377abcaf271c"      # 7z
)

while IFS= read -r -d '' path; do
    [[ -f "$path" ]] || continue
    head_hex=$(head -c 8 -- "$path" | od -An -tx1 | tr -d ' \n')
    for signature in "${signatures[@]}"; do
        if [[ "$head_hex" == "$signature"* ]]; then
            fail "$path looks like a Windows binary or installer (signature $signature)"
        fi
    done
done < <(git ls-files -z --cached --others --exclude-standard)

if ((failures > 0)); then
    echo "repo hygiene: $failures problem(s) found" >&2
    exit 1
fi
echo "repo hygiene: ok"
