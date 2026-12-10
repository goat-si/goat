# Wave 2 backend regression hunt: speech worker, wire contracts, ACP

## Goal

Find and fix P0/P1 regressions from the 2026-12-11 backend landings: the Rust speech worker (#5090), the wire
contract and golden parity work (#5103, #5110) with the frames added by #5093, #5094, #5097 and #5100, and the
Antigravity ACP hardening (#5100). Every confirmed P0/P1 gets a test that fails first, then the smallest fix.

## Baseline & Audit Evidence

Baseline `origin/goat2` 97315b2ae3 (2026-12-11). Three audit lanes (Codex `gpt-6.1-terra`, reasoning high), each in
its own worktree, then checked by the lead against the code and a fresh run. Severity: P0 = crash, hang, lost data or
a process left running on a shipped path; P1 = user-visible regression on a shipped path; P2/P3 recorded only.

| Area | What was checked | Verdict | Evidence |
|---|---|---|---|
| Speech worker lifecycle | stop, cancel, timeout, CPU retry in a fresh process; worker exits on stdin EOF | OK | `crates/goat2-host-speech/src/speech/helper.rs:214` (process group, `spawn_guard::ProcessTree`, `kill_on_drop`), `worker/mod.rs:133` (serves until EOF) |
| Speech worker environment | host runtime variables scrubbed before spawn; stderr to null | OK | `helper.rs:215-226` |
| Speech line protocol | CRLF, empty, oversized and EOF-terminated lines | OK | `worker/mod.rs:140-160` (`trim_ascii_end`, `MAX_LINE_BYTES`) |
| Speech native stdout | native library writing to fd 1 | suspected, not reproduced (no engine artifact in the checkout; the Node helper had no guard either) | `worker/native.rs` |
| Speech engine discovery | non-symlink check now starts at `<data dir>/tools`, so `tools` itself may be a symlink (the old check started above it) | P2 | `speech/mod.rs:374-393` |
| Speech request ids | `i64::MIN` id reaches `abs()` (debug panic, release accepts); the supervisor only sends positive ids | P3 | `worker/mod.rs:320` |
| Speech startup | `--speech-worker` runs before host initialisation | OK | `crates/goat2-host/src/main.rs:22` |
| Speech PCM | empty and odd-length input refused, sizes bounded | OK | `worker/pcm.rs:40` |
| Golden vectors | Rust, Go and TS read the same vectors; missing or empty files fail; Pen copy byte-identical and checked by the parity gate | OK | `crates/goat2-contracts/tests/golden_fixtures.rs:11`, `pen/internal/ident/golden_test.go:13` |
| Parity gate | `checkGolden` skips counts when the schema string is not `goat2-golden/1`; the real readers reject a wrong schema | P2 | `scripts/lib/surface-parity.ts:713` |
| Phone hello | TS drops malformed push metadata, Rust rejects the object; no current sender emits it | P2 | `packages/goat2-client/src/wire.ts:199`, `crates/goat2-contracts/src/phone.rs:333` |
| Live view frames (#5094) | Rust fixtures `live_view_control_changed` and `live_view_navigate` through `parseInboundFrame`/`scopeFrameThread` and `liveViewNavigateBody`; `human_navigate` handled by the desktop tab ops | OK | `packages/goat2-client/src/frameRouter.ts:84`, `apps/desktop/src/screen/ScreenTabOps.ts:897` |
| PR watch (#5110) | Rust `watch_thread_pull_request` fixture matches `setThreadPullRequestWatch` output | OK | `crates/goat2-contracts/tests/pr_card_state.rs:198` |
| HostFrame switch defaults | defaults ignore feeds owned by other listeners; no new variant dropped on a shipped path | OK | `packages/goat2-client/src/hostStore.ts:586`, `hostClient/frames.ts:406` |
| `thread.set_model` | local MCP limits `clientRequestId` to 256 UTF-16 units, the Pen surface checks only nonblank; both converge on `ChangeThread` | P2 | `crates/goat2-host-mcp/src/mcp/call_pipeline.rs:535`, `crates/goat2-host-ports/src/remote_symmetry.rs:253` |
| ACP `usage_update` and turn finalize | #5100 stopped `usage_update` from moving the finalize generation inside `on_session_update`, but `on_notification` still called `rearm_deferred_finalize()` (which bumps the generation) for every update, so a stream of usage updates kept a finished turn running | **P1, fixed** | `crates/goat2-engine-acp/src/engine/shared_rpc.rs:147` |
| ACP segment joins | coalescing removes one duplicated paragraph separator at a messageId join; the existing test requires it | suspected, not reproduced | `crates/goat2-engine-acp/src/items/projector/mod.rs` |
| ACP `usage_update.used` | not stored by the update handler; per-turn usage comes from the transcript; predates #5100 | suspected, not reproduced | `shared_rpc.rs` usage branch |
| ACP elicitation companions | custom-only answer sends the `*_other` companion without the required choice field; the existing test requires it | suspected, not reproduced | `crates/goat2-engine-acp/src/elicitation.rs` |

### P1: a usage stream keeps a finished Antigravity turn running

- Symptom: after the prompt settles, every `session/update` restarts the deferred finalize debounce, including
  `usage_update`, `session_info_update`, mode/config/command updates and dropped prompt echoes. An agent that keeps
  sending usage updates postpones turn completion for as long as it sends them.
- Cause: `Shared::on_notification` called `rearm_deferred_finalize()` unconditionally
  (`crates/goat2-engine-acp/src/engine/shared_rpc.rs:147` at 97315b2ae3); `rearm_deferred_finalize` increments
  `finalize_generation` (`shared_settle.rs:170`). #5100's test `usage_update_does_not_bump_deferred_finalize_generation`
  covered only `on_session_update`.
- Fix: rearm only when `on_session_update` reports activity, like the idle and transcript settlement timers next to
  it. Updates that end deferred work (background task completions, subagent and child session updates) still count as
  activity; the background hold is armed at prompt settle (`session_engine.rs:146`).
- Test: `usage_notification_does_not_rearm_deferred_finalize` (`protocol_v2_tests.rs`).

## Decisions

- Lead: severity of the ACP finding is P1 in the "left broken" sense: the pre-#5100 code also postponed finalize on
  usage updates, and #5100 set out to stop it but did not on the live notification path.
- Lead: P2/P3 items are recorded only (repository review rule: only P0/P1 block; P2/P3 fix forward).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_w2-regression-hunt` | Wave 2 lead | ACP finalize fix + this entry | see PR |

## Verification Proofs

All on branch `goat2_w2-regression-hunt` (base 97315b2ae3, fix 3cb23eee80), observed by the lead on lidge:

- RED: with `shared_rpc.rs` at 97315b2ae3 and the new test in place,
  `cargo test -p goat2-engine-acp --lib usage_notification_does_not_rearm_deferred_finalize` exits 101:
  `assertion left == right failed: usage must not postpone a settled turn, left: 2, right: 1`.
- GREEN: `cargo test -p goat2-engine-acp --locked` exits 0: 31 test binaries, 927 passed, 0 failed.
- `cargo fmt --check -p goat2-engine-acp` exits 0; `cargo clippy -p goat2-engine-acp --all-targets --locked -- -D warnings` exits 0.
- `cargo test -p goat2-contracts --locked` exits 0: 141 test binaries, 788 passed, 0 failed (includes the codegen drift
  test `tests/generated.rs` and the golden fixture reader `tests/golden_fixtures.rs`).
- Reported by lane A at 97315b2ae3: `cargo test -p goat2-host-speech` 58 passed, 0 failed; clippy and fmt clean.
- Reported by lane B at 97315b2ae3: `pen` `go test ./internal/ident/...` passed; `@goat2/client` tests 1,236 passed;
  focused client (41) and web (25) probes for live view, PR watch, artifact pins, storage measurement and Slack passed.
- Independent review (Codex `gpt-6.1-terra`, reasoning high), round 1 of the ACP fix: 0 P0/P1; every `session/update`
  path that returns false was walked and none ends deferred work.
- `node scripts/check-discipline.ts 97315b2ae3 HEAD`: 0 findings; `pnpm check:ratchets` exits 0;
  `pnpm check:parity`: 0 findings.
- NOT RUN: the real speech engine (no engine artifact in the checkout), Windows job-object behaviour, live Antigravity
  sessions, full CI.

## Open Gaps

- P2: speech engine discovery accepts a symlinked `<data dir>/tools`; restore the old check root.
- P2: the Pen surface does not apply the 256-unit `clientRequestId` limit of local MCP for `thread.set_model`.
- P2: parity gate `checkGolden` silently skips an unknown schema string.
- Suspected: native speech library output on stdout and ACP segment-join separator handling need a real engine and
  a recorded agy transcript respectively.
- NOT RUN: Windows job-object behaviour and abrupt host termination with the real speech engine.

