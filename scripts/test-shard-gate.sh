#!/usr/bin/env bash
# Fixture test for scripts/lib/shard_gate.py (the sharded long stage of lane-merge.sh --shard). Builds a tiny cargo
# workspace in ~/.cache/goat2/scratch/shard-gate-test (overwritten each run, removed at the end) and checks the
# verdict rules on this machine's own slots:
#   green units -> exit 0; a deterministic lone red -> 3 isolated reruns, still red -> exit 1; a test that fails once
#   and then passes -> FLAKE, exit 0; two reds -> no rerun, exit 1; exit 0 without a "test result:" line -> red;
#   "-- --skip <test>" reaches every test binary; a wrong or dirty checkout -> the gate could not run (exit 6).
# The fixture is a few seconds of cargo, not a load run; GOAT2_MERGE_SHARD_ALLOW_THIS_HOST lets it run on any machine.
# shellcheck disable=SC2015
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TOOL="$ROOT/scripts/lib/shard_gate.py"
W="$HOME/.cache/goat2/scratch/shard-gate-test"
rm -rf "$W"; mkdir -p "$W"
trap '[ -n "${KEEP_W:-}" ] || rm -rf "$W"' EXIT   # KEEP_W=1 keeps the fixture and logs for a look
# A git hook hands GIT_DIR to what it starts, and the repositories made below would then be that one.
unset "${!GIT_@}"
export GOAT2_MERGE_SHARD_ALLOW_THIS_HOST=1 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GOAT2_MERGE_SHARD_WEIGHTS="$W/weights.json"   # measured seconds stay in the fixture
export FX_DOC_OK=1   # without it the doc test of fx::three does not compile
FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }

mkdir -p "$W/ws/fx/src" "$W/ws/fx/tests" "$W/ws/fy/src" "$W/ws/fy/tests"
cat > "$W/ws/Cargo.toml" <<'EOF'
[workspace]
members = ["fx", "fy"]
resolver = "2"
EOF
for c in fx fy; do printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n' "$c" > "$W/ws/$c/Cargo.toml"; done
cat >> "$W/ws/fy/Cargo.toml" <<'EOF'

[[test]]
name = "noharness"
harness = false
EOF
cat > "$W/ws/fx/src/lib.rs" <<'EOF'
/// ~~~
/// assert_eq!(fx::two(), 2);
/// assert!(std::env::var("FX_DOC_BROKEN").is_err());
/// if let Ok(d) = std::env::var("FX_DOC_FLAKE_DIR") {
///     let seen = std::path::Path::new(&d).join("seen");
///     if !seen.exists() { std::fs::write(&seen, b"x").unwrap(); panic!("first doc run fails"); }
/// }
/// ~~~
pub fn two() -> u32 { 2 }
/// ~~~
/// let _ = env!("FX_DOC_OK");
/// ~~~
pub fn three() -> u32 { 3 }
#[cfg(test)]
mod tests { #[test] fn unit_ok() { assert_eq!(super::two(), 2); } }
EOF
cat > "$W/ws/fx/tests/pass.rs" <<'EOF'
#[test] fn passes() { assert_eq!(fx::two(), 2); }
#[test] fn sees_cargo_env() { assert!(std::env::var("CARGO_MANIFEST_DIR").unwrap().ends_with("fx")); }
EOF
cat > "$W/ws/fx/tests/fail.rs" <<'EOF'
#[test] fn ok_one() {}
#[test] fn broken() { if std::env::var("FX_BROKEN").is_ok() { panic!("deterministic red"); } }
EOF
cat > "$W/ws/fx/tests/flaky.rs" <<'EOF'
#[test] fn once() {
    let Ok(dir) = std::env::var("FX_FLAKE_DIR") else { return };
    let seen = std::path::Path::new(&dir).join("seen");
    if !seen.exists() { std::fs::write(&seen, b"x").unwrap(); panic!("first run fails"); }
}
EOF
cat > "$W/ws/fy/src/lib.rs" <<'EOF'
pub fn one() -> u32 { 1 }
EOF
cat > "$W/ws/fy/tests/other.rs" <<'EOF'
#[test] fn second_red() { if std::env::var("FY_BROKEN").is_ok() { panic!("second red"); } }
EOF
cat > "$W/ws/fy/tests/noharness.rs" <<'EOF'
fn main() { if std::env::var("FY_SILENT_FAIL").is_ok() { std::process::exit(0) } println!("test result: ok. 1 passed; 0 failed; 0 ignored"); }
EOF
printf 'target/\n' > "$W/ws/.gitignore"
( cd "$W/ws" && cargo generate-lockfile -q && git init -q && git add -A && git -c user.name=f -c user.email=f@x.invalid commit -qm fixture &&
  echo '// second commit' >> fy/src/lib.rs && git -c user.name=f -c user.email=f@x.invalid commit -qam second )
SHA=$(git -C "$W/ws" rev-parse HEAD)

run() {  # run <name> <expected exit> [VAR=value ...] -- <tool args>
  local name=$1 want=$2; shift 2
  local envs=(); while [ "$1" != -- ]; do envs+=("$1"); shift; done; shift
  local rc=0
  env ${envs[@]+"${envs[@]}"} python3 "$TOOL" run --sha "$SHA" --root "$W/ws" --hosts local:2 --out "$W/out-$name" "$@" > "$W/$name.log" 2>&1 || rc=$?
  if [ "$rc" = "$want" ]; then ok "$name: exit $rc"; else fail "$name: exit $rc, want $want"; sed 's/^/    /' "$W/$name.log" | tail -40; fi
}
has() { grep -q -- "$2" "$W/$1.log" && ok "$1: says '$2'" || { fail "$1: missing '$2'"; sed 's/^/    /' "$W/$1.log" | tail -30; }; }

run green 0 -- --crate fx --crate fy
has green "shard verdict: GREEN (8 units)"
[ "$(wc -l < "$W/out-green/summary.tsv")" -eq 8 ] && ok "green: summary has one line per unit" || fail "green: summary lines"
grep -q '\*:doc:all' "$W/out-green/summary.tsv" && grep -q 'test result: ok. 2 passed' "$W/out-green/local/__doc_all.log" &&
  ok "green: the doc tests are one unit and ran" || fail "green: no doc unit, or the doc test did not run"
[ -f "$W/out-green/local/fx_test_pass.log" ] && ok "green: per-binary log kept" || fail "green: no per-binary log"

run lone_red 1 FX_BROKEN=1 -- --crate fx
has lone_red "rerunning it alone 3 times"
has lone_red "isolated reruns of fx:test:fail: 0 of 3 green"
has lone_red "RED fx:test:fail on local"
has lone_red "failing broken"

mkdir -p "$W/flake"
run flake 0 "FX_FLAKE_DIR=$W/flake" -- --crate fx
has flake "isolated reruns of fx:test:flaky: 3 of 3 green"
has flake "FLAKE (not blamed): fx:test:flaky (once)"

run two_reds 1 FX_BROKEN=1 FY_BROKEN=1 -- --crate fx --crate fy
has two_reds "isolated reruns of fx:test:fail: 0 of 3 green"
has two_reds "isolated reruns of fy:test:other: 0 of 3 green"
has two_reds "2 red"

# Per-binary results kept across runs on the same Rust inputs (--cache-dir/--cache-key, as lane-merge.sh passes them).
run cache_red 1 FX_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k1
run cache_skip 0 FX_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k1 -- --skip broken
has cache_skip "resume: all 5 test binaries passed before on the same Rust inputs (key k1); nothing reruns"
has cache_skip "resume: fx:test:fail counts green: red earlier only in tests now skipped (broken)"
[ ! -d "$W/out-cache_skip/local" ] && ok "cache_skip: no test binary ran" || fail "cache_skip: a test binary ran"
run cache_noskip 1 FX_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k1
has cache_noskip "resume: 4 of 5 test binaries kept from earlier runs"
has cache_noskip "RED fx:test:fail on local"
run cache_newkey 1 FX_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k2
grep -q "resume:" "$W/cache_newkey.log" && fail "cache_newkey: kept results across Rust inputs" || ok "cache_newkey: other Rust inputs keep nothing"
# Results belong to one package selection: crate fx green says nothing about crate fy (its doc tests, its features).
run sel_a 0 -- --crate fx --cache-dir "$W/cache" --cache-key k3
run sel_b 1 FY_BROKEN=1 -- --crate fy --cache-dir "$W/cache" --cache-key k3
grep -q "resume:" "$W/sel_b.log" && fail "sel_b: kept results of another selection" || ok "sel_b: another selection keeps nothing"
has sel_b "RED fy:test:other on local"
# A doc-test failure never turns green by a skip from the cache: the doc unit runs again.
run doc_red 1 FX_DOC_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k5
run doc_skip 0 FX_DOC_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k5 -- --skip two
[ -f "$W/out-doc_skip/local/__doc_all.log" ] && ! grep -q "doc:all counts green" "$W/doc_skip.log" &&
  ok "doc_skip: the doc-test unit ran again" || fail "doc_skip: the doc-test unit was taken from the cache"
# A flaky named doc test next to a doc test that does not compile: the reruns run the whole doc unit, so the compile
# failure keeps it red (rerunning only the named test would have passed it as a flake).
mkdir -p "$W/docflake"
run doc_flake_compile 1 -u FX_DOC_OK "FX_DOC_FLAKE_DIR=$W/docflake" -- --crate fx
has doc_flake_compile "isolated reruns of \*:doc:all: 0 of 3 green"
has doc_flake_compile "RED \*:doc:all on local"
# A shard host's results are written only after the desk confirmed its unit list. Stopped before that: nothing kept.
rm -rf "$W/out-stopped"; mkdir -p "$W/out-stopped"
env FX_BROKEN=1 python3 "$TOOL" run --sha "$SHA" --root "$W/ws" --hosts local:1,test-remote-green --out "$W/out-stopped" \
  --go-file "$W/out-stopped/go" --crate fx --cache-dir "$W/cache" --cache-key k6 > "$W/stopped.log" 2>&1 &
pid=$!
for _ in $(seq 1 120); do grep -q "test-remote-green: ready" "$W/stopped.log" && break; sleep 0.5; done
sleep 4; kill -TERM "$pid"; wait "$pid" 2>/dev/null || true
run after_stop 1 FX_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k6
grep -q "resume:" "$W/after_stop.log" && fail "after_stop: kept a shard host's results from a stopped round" ||
  ok "after_stop: a stopped round kept no shard-host result"
has after_stop "RED fx:test:fail on local"
# A host whose list differs is dropped and none of its (here: all green) results are written.
rm -rf "$W/out-mis2"; mkdir -p "$W/out-mis2"
# fresh weights: every binary weighs the same, so the slow host takes real binaries first and the phantom one last
env FX_BROKEN=1 GOAT2_MERGE_SHARD_WEIGHTS="$W/none.json" python3 "$TOOL" run --sha "$SHA" --root "$W/ws" --hosts local:1,test-remote-extra-unit+green+slow --out "$W/out-mis2" \
  --go-file "$W/out-mis2/go" --crate fx --cache-dir "$W/cache" --cache-key k7 > "$W/mis2.log" 2>&1 &
pid=$!
for _ in $(seq 1 120); do grep -q "test-remote-extra-unit+green+slow: ready" "$W/mis2.log" && break; sleep 0.5; done
sleep 3; : > "$W/out-mis2/go"; wait "$pid" 2>/dev/null || true
has mis2 "test-remote-extra-unit+green+slow: dropped ("
run after_mis 1 FX_BROKEN=1 -- --crate fx --cache-dir "$W/cache" --cache-key k7
has after_mis "RED fx:test:fail on local"

run silent 1 FY_SILENT_FAIL=1 -- --crate fy
has silent "no final 'test result:' line"

run skip 0 FX_BROKEN=1 -- --crate fx -- --skip broken
has skip "shard verdict: GREEN"

run wrong_sha 6 -- --crate fx --sha "$(git -C "$W/ws" rev-parse HEAD~1)"
echo '// dirt' >> "$W/ws/fx/src/lib.rs"
run dirty 6 -- --crate fx
git -C "$W/ws" checkout -q -- fx/src/lib.rs

# Shard-host bookkeeping, with a fake shard host (a worker on this machine the orchestrator treats as remote).
only_local() { awk -F'\t' '$3 != "local" { bad = 1 } END { exit bad }' "$W/out-$1/summary.tsv" &&
  ok "$1: every counted result is the desk's" || fail "$1: a result from the shard host counted"; }
# A host whose unit list differs from the desk's is dropped; its late results (it is slow) never count.
rm -rf "$W/out-mismatch"; mkdir -p "$W/out-mismatch"
GOAT2_MERGE_SHARD_WEIGHTS="$W/none.json" python3 "$TOOL" run --sha "$SHA" --root "$W/ws" --hosts local:1,test-remote-extra-unit+slow --out "$W/out-mismatch" \
  --go-file "$W/out-mismatch/go" --crate fx > "$W/mismatch.log" 2>&1 &
pid=$!
for _ in $(seq 1 120); do grep -q "test-remote-extra-unit+slow: ready" "$W/mismatch.log" && break; sleep 0.5; done
sleep 1; : > "$W/out-mismatch/go"
rc=0; wait "$pid" || rc=$?
[ "$rc" = 0 ] && ok "mismatch: exit 0" || { fail "mismatch: exit $rc"; sed 's/^/    /' "$W/mismatch.log" | tail -30; }
has mismatch "test-remote-extra-unit+slow: dropped ("
only_local mismatch
run remote_red 0 -- --crate fx --hosts local:1,test-remote-red
has remote_red "running it again on the desk"
has remote_red "shard verdict: GREEN"
only_local remote_red
run remote_die 0 -- --crate fx --hosts local:1,test-remote-die
has remote_die "dropped (its link closed"
has remote_die "shard verdict: GREEN (5 units)"

[ "$FAILS" = 0 ] && { echo "test-shard-gate: all checks passed"; exit 0; }
echo "test-shard-gate: $FAILS check(s) failed"; exit 1

