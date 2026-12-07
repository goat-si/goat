#!/usr/bin/env bash
# Runs the fold.rs oracle (fold_oracle.rs) over the seeded queue traces and rewrites the committed digests
# (src/testing/foldOracleDigests.json). The oracle's manifest and source go to the scratch folder (no build output
# there); it builds into this worktree's own target/ (the lane's build folder, AGENTS.md section 2), with the repo's
# goat2-contracts and goat2-thread-store as path dependencies. The workspace never builds it.
#   packages/goat2-client/oracle/run.sh [count]   (default 5000 traces)
set -euo pipefail
pkg_dir="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$pkg_dir/../.." && pwd)"
count="${1:-5000}"
scratch="${HOME}/.cache/goat2/scratch/goat2-client/fold-oracle"
rm -rf "$scratch"
mkdir -p "$scratch/src"
cp "$pkg_dir/oracle/fold_oracle.rs" "$scratch/src/main.rs"
cat > "$scratch/Cargo.toml" <<EOF
[package]
name = "goat2-client-fold-oracle"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
goat2-contracts = { path = "$repo/crates/goat2-contracts" }
goat2-thread-store = { path = "$repo/crates/goat2-thread-store" }
serde_json = "1"

[profile.dev]
debug = false
incremental = false
EOF
cp "$repo/Cargo.lock" "$scratch/Cargo.lock"
GOAT2_REPO="$repo" cargo build --quiet --manifest-path "$scratch/Cargo.toml" --target-dir "$repo/target"
cd "$pkg_dir"
node --experimental-strip-types oracle/cli.ts emit "$count" \
  | "$repo/target/debug/goat2-client-fold-oracle" \
  | node --experimental-strip-types oracle/cli.ts digest "$(git -C "$repo" log -1 --format=%H -- crates/goat2-thread-store/src/fold.rs crates/goat2-contracts/src)" > src/testing/foldOracleDigests.json
echo "wrote src/testing/foldOracleDigests.json ($count traces)"
