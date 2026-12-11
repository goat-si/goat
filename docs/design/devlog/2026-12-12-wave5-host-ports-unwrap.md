# 2026-12-12: host-ports production unwrap/expect removal (Wave 5 PR-068)

## Scope

Part 1 ratchet `rust-production-unwrap-expect`. The wave plan named
`crates/goat2-host-ports/src/mcp/key_domains/merge_back.rs` and
`crates/goat2-host-assets/src/assets/{thread_media,host_media}.rs`. Measured on `origin/goat2` `bb25a0a15b3`
with `scripts/lib/ratchet-source.ts`:

- `thread_media.rs` and `host_media.rs`: 0 production calls (all of their calls sit in test modules).
- `merge_back.rs`: 4 counted calls, all inside `#[cfg(all(test, not(windows)))] mod tests` test helpers. The analyzer
  only recognised `cfg(all(...test...))` without nested parentheses, so the module counted as production.
- The real top production sites in the two crates: `push/doorbell.rs` (23), `forge/ws/pr_writes.rs` (19),
  `bot/async_promise.rs` (10), `mcp/code_mode.rs` (10), `mcp/cell_recover.rs` (9), `mcp/keys.rs` (7). host-assets
  has 5, all `Regex::new(<literal>)` statics.

## Changes

- `scripts/lib/ratchet-source.ts`: `CFG_ALL_TEST` accepts one level of nested terms and requires `test` as a
  top-level term of `all(...)`; `all(not(test), unix)` and `all(unix, any(test, feature = "x"))` stay production.
- `crates/goat2-host-ports/src/sync.rs`: `lock()` takes the guard back from a poisoned mutex (the crate-wide
  `unwrap_or_else(PoisonError::into_inner)` convention). Used by doorbell state, Code Mode probe slots, cell recovery
  maps and the keyed-record connection, where a panicking holder used to turn every later call into a panic.
- `push/doorbell.rs`: `Doorbell::spawn`/`spawn_with` return `Result<Self, reqwest::Error>`; host start
  (`crates/goat2-host/src/server.rs`) returns that as a start error with context instead of panicking. The retry delay
  uses `let Some(..) else` instead of `delay.unwrap()`.
- `scripts/ratchets.json`: `rust-production-unwrap-expect` ceiling 2113 -> 1935 (measured after the change).

Left as they are, with the reason: `pr_writes.rs` `serde_json::to_value(<contract input>)` (a derived `Serialize` of
string-keyed contract types cannot fail, and `take_read` returns the unconsumed frame on `Err`, so an error path
needs a wider rework); `async_promise.rs` and host-assets `Regex::new` of literals (a bad literal is a build-time bug
the crate tests already compile).

## Proofs

- RED on `2b6628189d7` (tests only): `cargo test -p goat2-host-ports --lib -- poison` 0 passed, 4 failed
  (`code_mode_probes: PoisonError`, `active_code: PoisonError`, `mcp keys: PoisonError`, doorbell `unwrap()` on
  `PoisonError`); `node --test --test-name-pattern='nested predicates' scripts/lib/ratchets.test.ts` failed with
  actual `[3, 6, 8, 10]` against expected `[6, 8, 10]`.
- GREEN: `cargo test -p goat2-host-ports -p goat2-host-assets` (212 + 246 lib tests and the integration targets, 0
  failed); `node --test 'scripts/lib/**/*.test.ts'` pass; `cargo clippy -p goat2-host-ports -p goat2-host-assets
  -p goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings` exit 0; `cargo fmt --all --check`,
  `pnpm check:ratchets`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts
  origin/goat2 HEAD` (0 findings).
- NOT RUN: workspace-wide `cargo clippy --all-targets` (the change reaches host-ports and its callers in
  goat2-host-mcp-dispatch and goat2-host, which were linted).
