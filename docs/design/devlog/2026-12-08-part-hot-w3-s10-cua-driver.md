# PART_HOT W3 slice 10: the cua/driver.rs and cua/helper.rs splits

## Goal

`crates/goat2-host-cua/src/cua/driver.rs` (8,957 lines) and `cua/helper.rs` (6,378) are cut into topic modules with
zero behavior change: both parents under 5,000 lines, every new production module under 950,
`rust-file-lines-over-5000` down by exactly 2, `rust-file-lines-over-1000` not up, tracing targets, public paths and the
`cargo test -p goat2-host-cua --lib -- --list` names unchanged.

## Baseline & Audit Evidence

- Baseline goat2 `71ff7ddfb22` (2026-12-08). Observed: the only open split PR (#4394, W3 slice 6) touches
  `goat2-host-screen`, not `goat2-host-cua`.
- Layout of `driver.rs`: imports and env consts 1-94; Linux display env 95-273; helper/transport/startup types 274-394;
  helper app discovery 395-553; `DriverLaunch` 554-770; error, reply, hello, callback and overlay ack types 771-1000;
  embedded daemon endpoint and exchange 1001-1394; inline `#[cfg(windows)] mod win_process` 1395-1658; child liveness
  and signals 1659-1742; human input event parsing 1743-1797; inline `#[cfg(target_os = "macos")] mod macos_spawn`
  1798-2881 (1,084 lines); stderr reader and overlay channel 2882-3006; `DriverKillHandle` 3007-3240; backend types and
  `CuaDriver` 3241-3362; `impl CuaDriver` 3363-4795 (1,433 lines); reply envelopes and refusals 4799-5149; a second
  `impl CuaDriver` (`call_envelope`) 5150-5425; `reply_from_parts`, `write_private` 5426-5562; `mod tests` 5563-8957.
- Layout of `helper.rs`: imports, hello features, legacy cleanup 1-195; peer lock 196-562; version floor 563-714;
  `HelperSource`, `HelperGrants`, `HelperProbeError` 715-799; probes 800-1198; bundle checks and `InstallerOps`
  1199-1484; installer 1485-2237; resolution cache 2238-2532; resolution 2533-2753 and 3708-3848; service client
  2754-3165; service manager and session channel 3166-3707; `mod tests` 3849-6378.
- Inferred: no `macro_rules!`, `include!`, `include_str!`, `file!`, `line!`, `module_path!` or `#[path]` in either file.
  Two tracing calls in moved code had no `target:` (`CuaDriver::shutdown`, now `driver/session.rs`); they get
  `target: "goat2_host_cua::cua::driver"`, the target they had. Every other moved tracing call already names one.
- `scripts/lib/ratchet-source.ts` `PRE_EXEC_ALLOWLIST` keys `cua/driver.rs` (one `pre_exec`, in
  `CuaDriver::start_mcp_stdio`). That method stays in `driver.rs`, so the key is unchanged.

## Decisions

Method (the slice 5/6 pattern):

- Cuts fall on whole items, or whole methods of `impl CuaDriver`, with their leading docs, attributes and comments
  (a small Rust lexer finds the boundaries). Moved code keeps its order. Each new file starts with `//!` topic docs and
  `use super::*;` (except `child_process`, whose code needs nothing from the parent). Moved methods sit in one more
  `impl CuaDriver` block per file.
- The parent declares each topic module and re-exports it with `pub use self::x::*;` when it holds `pub` items,
  `pub(crate) use` for `pub(crate)` ones, a private `use` otherwise, and none for method-only files, so
  `crate::cua::driver::<item>`, `crate::cua::helper::<item>`, the parent's inline `macos_spawn`, and the tests'
  `use super::*` keep resolving. `child_process` (all `cfg(unix)`) and `linux_env` (all
  `cfg(any(target_os = "linux", test))`) are declared and imported under that same cfg, so no glob goes unused on
  another target.
- Moved private items, fields of moved structs and private methods become `pub(super)`; `pub(super)` becomes
  `pub(in crate::cua)`; `pub`/`pub(crate)` are unchanged. `super::` in moved code becomes `crate::cua::`. Tuple structs
  whose private field another topic builds (`OverlayTaskGuard`) and helpers only one topic and the tests use
  (`reply_from_parts`) stay in the parent.
- Inline modules move whole: `mod tests` becomes `driver/tests.rs` and `helper/tests.rs`, `mod win_process` becomes
  `driver/win_process.rs`, each dedented one level (except lines inside multi-line literals) with its attributes left at
  the declaration, so test names and module paths are unchanged. `macos_spawn` (1,084 lines) stays inline in `driver.rs`:
  as its own file it would be a new file over 1,000 lines.
- The split is produced by a scratch script and checked by a second one (not committed) that compares each moved range and
  each parent with the original, token for token: whitespace and trailing commas ignored, string, char literals and
  comments exact. It accepts only the edits above, plus two `rustfmt` reflows caused by the longer `crate::cua::` paths: a
  closure body wrapped in a block (`move || { ... }`, no statement inside) and a trailing comma before `>`.
- Ratchets: `rust-file-lines-over-5000` down by 2 (14 -> 12 on goat2 `e4e9595cbc1`). `rust-file-lines-over-1000` count down by 1, ceiling left at 250 (`helper.rs` drops under
  1,000; `driver.rs` stays over it at 2,248; no new production file over 950; `tests.rs` files are outside the
  production ratchets).

New files:

| File | Lines | Content |
|---|---|---|
| `driver.rs` | 2,248 | types, `CuaDriver`, `start_mcp_stdio`, `macos_spawn`, event parsing, `reply_from_parts`, `write_private` |
| `driver/linux_env.rs` | 184 | systemd display env hydration, Wayland opt-in |
| `driver/helper_app.rs` | 187 | `HelperApp`, bundled helper discovery |
| `driver/launch.rs` | 221 | `DriverLaunch`, executable choice |
| `driver/daemon.rs` | 396 | daemon endpoint, metadata, exchange, timeouts |
| `driver/win_process.rs` | 258 | Windows job object process tree (was inline) |
| `driver/child_process.rs` | 84 | child liveness, process group, signals |
| `driver/overlay_channel.rs` | 125 | stderr reader, overlay channel |
| `driver/kill_handle.rs` | 230 | `DriverKillHandle` |
| `driver/start.rs` | 250 | `CuaDriver` constructors, shared helper session start |
| `driver/embedded_start.rs` | 291 | `start_embedded_daemon` |
| `driver/session.rs` | 418 | overlay commands, turn end, cursor frames, liveness, shutdown |
| `driver/calls.rs` | 408 | `call`, `call_with_images`, `call_raw`, `call_envelope` |
| `driver/envelope.rs` | 356 | screenshot withholding, automation and manifest refusals, image size |
| `driver/tests.rs` | 3,381 | `mod tests` (was inline) |
| `helper.rs` | 302 | hello features, legacy cleanup, source/grant/probe error types |
| `helper/peer_lock.rs` | 371 | helper peer lock |
| `helper/version_floor.rs` | 153 | version compare, version floor |
| `helper/probe.rs` | 402 | stderr drain, hello and grant probes |
| `helper/installer_ops.rs` | 294 | bundle checks, `InstallerOps`, `MacInstallerOps` |
| `helper/install.rs` | 763 | managed helper installer |
| `helper/resolution_cache.rs` | 292 | resolution cache and fingerprints |
| `helper/resolve.rs` | 386 | direct, cached and packaged resolution |
| `helper/service_client.rs` | 416 | helper service client |
| `helper/service_manager.rs` | 534 | service manager, session leases, session channel |
| `helper/tests.rs` | 2,520 | `mod tests` (was inline) |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_w3_s10_cua_driver_split` | R3-W3-S10-CUA-DRIVER | this slice | see PR (2026-12-08) |

## Verification Proofs

On the branch commit over goat2 `e4e9595cbc1` (goat2 after the baseline `71ff7ddfb22` touches no `goat2-host-cua`
file), Linux x86_64:

- `cargo test -p goat2-host-cua --lib -- --list` -> 609 tests; sorted list identical to the one taken on the original files
  (`diff` empty).
- `cargo test -p goat2-host-cua --lib` -> 602 passed, 0 failed, 7 ignored.
- `cargo check -p goat2-host-cua` and `cargo check -p goat2-host-cua --tests` -> 0 warnings.
- `cargo clippy -p goat2-host-cua --tests --no-deps -- -D warnings` -> exit 0.
- `cargo check --workspace --tests` -> exit 0, 0 warnings.
- `cargo fmt --all --check` -> ok.
- `pnpm check:ratchets` -> pass: `rust-file-lines-over-5000` 12 / 12 (14 on goat2 `e4e9595cbc1`, down 2),
  `rust-file-lines-over-1000` 242 / 250 (not up). `node --test scripts/lib/ratchets.test.ts` -> 11 passed.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates.
- Split verifier (lexer based; literals and comments exact; trailing commas ignored only before `]`, `}`, `>` and before
  the `)` of a call, signature, macro or multi-element group, so `(x,)` stays distinct) -> every moved range and both
  parents identical to the original.
- Sizes: `driver.rs` 2,248 lines, `helper.rs` 302; production children 84-763; `tests.rs` 3,381 and 2,520.
- Rebased onto goat2 `1e70465cf24` (#4396, no `goat2-host-cua`, ratchet or discipline script change) before push:
  `cargo check -p goat2-host-cua --tests` ok, `pnpm check:ratchets` 12 / 12 and 242 / 250, discipline 0 findings.
- PR #4399 merged goat2 `b8e877235e7` once (#4398, W3 slice 7, had set `rust-file-lines-over-5000` to 11): the ceiling
  is now 9 (11 - 2), and `pnpm check:ratchets` on the merge passes with 9 / 9 and 242 / 250.

NOT RUN: macOS and Windows builds (this host has only the Linux target; the cfg-gated moved code keeps its cfgs, uses
`crate::cua::` paths to the same items, and `child_process`/`linux_env` are declared under their contents' cfg so no
glob import goes unused there); full `cargo test --workspace`.

Review: Terra (gpt-6.1-terra xhigh) plan audit APPROVE (P2: verifier comma normalization, tightened as above; P2:
discipline check blind to `tests.rs`, Open Gap 2). Code review round 1 APPROVE on `11fda53ab7d`, no P0/P1; P3 (blank line
at the end of this file) fixed.

## Open Gaps

1. `driver.rs` keeps the inline `macos_spawn` module (1,084 lines) and `start_mcp_stdio` (366); splitting
   `macos_spawn` into its own topic files is a later slice.
2. `scripts/check-discipline.ts` does not treat a `tests.rs` file as a test path, so test-only rules skip the moved
   `driver/tests.rs` and `helper/tests.rs` (their lines are unchanged from the inline modules). Same as slice 5.
