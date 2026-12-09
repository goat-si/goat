# P4-F: release profile and child model/options inheritance

## Goal
Shipped Rust binaries build with thin LTO and stripped symbols, and a child agent (`thread.start`,
`task.create` local or remote, `thread.launch`) keeps its parent's model and provider options
(`reasoningEffort` included) unless the call names others, without carrying one provider's options to
another.

## Baseline & Audit Evidence
Baseline `origin/goat2` 2d63fffcb11 (2026-12-09). Read from code at that commit:
- `crates/goat2-host-core/src/core/mcp_ops/child_start.rs` (child_selection): exact inheritance
  without a target, and same-model option merging, already worked. A model switch on the same instance
  dropped every parent option, so the child fell back to the provider's default effort.
- `crates/goat2-host-core/src/mcp/remote_dispatch/task_create.rs`: a remote task naming only a model
  or only options sent the requested options alone, replacing the parent's instead of merging.
- `crates/goat2-host-core/src/mcp/remote_dispatch/thread_launch.rs`: a `modelSelection` naming the
  caller's own instance and model without `options` dropped the caller's options.
Observed: two of the four new host tests in `child_model_inherit_tests.rs` failed on the baseline
(same-instance model switch, launch without options); the other two pass before and after.

## Decisions
- Pure rules live in `crates/goat2-host-api/src/api/child_options.rs` (host-core production lines go
  down: ratchet 170288 -> 170284).
- Same instance, other model: carry only the options the new model's descriptors accept (id and
  value); none when its descriptors are unknown. Another instance: carry none. v1 resolveTarget does
  not carry across a model switch; this goes further for the "no silent effort drop" requirement.
- Remote: the peer's descriptors are unknown here, so a remote model switch carries none.
- Review r1 (P1): a keyed remote launch now pins its outbound selection on the pending receipt
  (`SentLaunch::pinned`, kept in the pending response JSON, no persisted struct change). Review r2
  (P1): a pin that cannot be written is taken back and the launch is refused (`not_available`, retryable).
- Release link: thin LTO internalizes std's weak `__isPlatformVersionAtLeast`, which static ONNX
  Runtime's CoreML objects need on macOS. `crates/goat2-memory/build.rs` links `libclang_rt.osx.a`
  for macOS static-ORT builds only, found in the Xcode developer folders without spawning a process
  (spawn ratchets).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat2_part4_p4f_release_profile_and_child_inherit | P4-F lane | this slice | see PR |

## Verification Proofs
- `cargo test --locked -p goat2-host-core -p goat2-host-api`: 1452 + 32 passed, 0 failed (final head).
- Targeted host-core (`remote_dispatch child_model_inherit bot_work_kind`): 93 passed; pin test passed.
- `cargo test --locked -p goat2-memory`: all suites passed.
- `cargo clippy -p goat2-memory -p goat2-host-core -p goat2-host -p goat2-host-api --all-targets --locked -- -D warnings`: clean.
- `cargo fmt --check`, `cargo metadata --locked`, `pnpm check:ratchets` (exit 0), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- macOS arm64 `cargo build --release --locked` of goat2-host (static ORT and `semantic-onnx-dynamic`),
  goat2-acp-mcp-bridge, goat2-screen-cell: links, no .dSYM, `goat2 --version` runs. Before the
  build.rs fix the static-ORT link failed under thin LTO; with `CARGO_PROFILE_RELEASE_LTO=false` it linked.
- NOT RUN: Linux (cargo zigbuild) and Windows (cargo xwin / MSVC) release builds; full release CI (`scripts/ci-full.sh`); Dev app packaging and signing.

## Open Gaps
- P2: stripped release binaries give symbol-less backtrace frames, and no dSYM/PDB is archived for symbolication.
- P2: remote model switches carry no options (peer descriptors unknown here).

## 2026-12-09 follow-up: audit of the remaining P4-F items
Baseline `origin/goat2` 4d22122afc. Items 1 (release profile) and 3 (child inheritance) are the work above,
already on `goat2`: root `Cargo.toml` `[profile.release]` has `lto = "thin"`, `strip = "symbols"`.

### Zero-orphan quit (gap found, fixed)
- Inferred from code: codex and other engines run in their own process groups
  (`crates/goat2-engine-codex/src/process.rs` `process_group(0)`), so the desktop's SIGTERM/SIGKILL of the
  host group (`apps/desktop/src/hostProcessGroup.ts` `killGroup`) never reaches them. The host ends them in
  its own shutdown (`crates/goat2-host-core/src/core/host_lifecycle.rs`, `ENGINE_SHUTDOWN_BUDGET` 3 s, after
  sequential steps such as the Pen stop with an 8 s budget), then removes `host.json`. When that shutdown is
  cut short (the app's grace ran out and it SIGKILLed the host, or the host crashed), the engine groups recorded
  in `host.json` `engineGroups` ran on until the next host start (`crates/goat2-host/src/server.rs`
  `kill_leftovers`); in a crash-loop pause or after quit that could be hours.
- Fix (desktop only, host-core untouched): `endRecordedEngineGroups` in `apps/desktop/src/hostProcessGroup.ts`
  applies `kill_leftovers`' rule: only a `host.json` naming the ended host's pid and the instance that host
  published (a later host that got the same pid is never taken for it), only groups whose leader still has the
  recorded identity (start time + executable, `ps -o lstart= -o comm=` in C/UTC), SIGKILL, POSIX only. The
  identity probes run at once under one 3 s deadline that never waits for a probe to exit, and nothing is
  signalled after it. `HostSupervisor.stop()` and `#endGroup` (crash recovery, hung host, restart) call it
  after the host group is gone.
- Review r1 (Codex gpt-6.1-terra xhigh, REQUEST_CHANGES): P1 pid-only record match (fixed: instance bound);
  P1 unbounded serial probes on quit (fixed: one deadline); P2 the identity is second-granular start time +
  command name and there is a gap between probe and signal; the host's own `kill_leftovers` shares it
  (fix forward, not changed here).
- Review r2 (same reviewer, final round): P1 a verified group waited for slower probes before its signal, so
  its pgid could be reused meanwhile (fixed: each group is signalled right after its own probe matched, red test
  first); P2 a host that starts an engine and crashes before it is ready has no captured instance, so its engines
  wait for the next host start (fix forward: engines start only for runs on a ready host).
- Observed: the two new supervisor tests (quit after a shutdown that ran out of grace; crash recovery) failed
  before the wiring (engine group alive) and pass after; the identity test proves a reused pgid and another
  host's record are never signalled.
- Empty-preview fast quit: inferred from code, already in place. `createMainQuit` caps browser and passkey close
  at 2 s, and `PreviewManager.destroy` with no tabs skips the per-tab loop.

### Git stat cost (no confirmed gap)
All host git runs with `GIT_OPTIONAL_LOCKS=0` (`crates/goat2-host-worktree/src/worktree/git.rs`), so status
never writes a refreshed index. The only lasting cost would be racily clean (size-smudged) entries. Observed on
Linux: a fresh `git worktree add` of 4000 files had 0 smudged entries and `git status --porcelain=2` took about
35 ms both before and after `git update-index --refresh`. Status is already single-flight
(`crates/goat2-host-forge/src/forge/git_actions/status_singleflight_tests.rs`). No change made.
NOT RUN: the same measurement on macOS APFS.

### Dual-ASAR split (deferred)
Not implemented: one `Resources/app.asar` (`apps/desktop/scripts/pack-app-asar.ts`) under the
`OnlyLoadAppFromAsar` and embedded ASAR integrity fuses, with integrity stamped for that one key in Info.plist and
the Windows exe resource (`windows-asar-integrity.ts`). A second archive needs integrity entries on both platforms
and fuse review; it belongs in a dedicated packaging PR, not this slice.

### Verification (follow-up)
- `node --test apps/desktop/src/hostSupervisor.test.ts src/hostAttach.test.ts`: 80 passed, 0 failed (after r1
  fixes). An earlier run had O1-01/O1-02 time out, and they timed out on the unchanged baseline too in the same
  window: timing-sensitive on this loaded Linux host, unrelated to this change.
- Desktop `pnpm typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`, `cargo fmt --all --check`: pass.
- NOT RUN: macOS quit with a live codex engine in the packaged Dev app.
