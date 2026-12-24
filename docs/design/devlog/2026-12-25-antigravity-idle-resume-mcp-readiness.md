# Antigravity: GOAT tools missing on the first turn after an idle recycle

## Goal
After GOAT stops an idle `agy acp` process and resumes it, `mcp_goat_goat_call`, `mcp_goat_goat_describe` and the other GOAT
tools must be registered before the first prompt is sent. The false "server restart" notice must be handled once and
must never be repeated by GOAT.

Class C3 (ACP engine, stdio bridge, MCP host listing). Base `origin/goat2` `2aff86aff37`. Follows
[2026-12-13-antigravity-idle-reclaim-false-restart-notice.md](./2026-12-13-antigravity-idle-reclaim-false-restart-notice.md).

## Evidence (real `agy` 1.6.3 on macOS, a fake stdio `goat` server with adjustable delays)

| Case | Result |
|---|---|
| Resume, `tools/list` immediate | Tool call works |
| Resume, `tools/list` slower than about 5 s | `session/resume` still answers success. `agy` logs `Failed to preload the session's MCP servers: context deadline exceeded` and terminates the bridge |
| Prompt sent right after that | `agy` starts the server again without waiting. Even with tools listed 80 ms after the prompt, the call fails with `unknown tool: "mcp_goat_goat_call"` |
| Second `session/resume` with the same `mcpServers`, same process, then the prompt | Tools load, the call works. Also works after a fast MCP failure, and after `session/new` before any prompt |
| Second `session/resume` with one changed env value | The server is registered under another name (`mcp_goat_8ff32b75_goat_call`), so the call fails with the same error |
| Repeat `session/resume` when the tools are already loaded | Answers in 6 ms, nothing is started again and nothing is listed again |
| Shutdown order after the limit | `agy` closes the bridge's stdin, sends SIGTERM 200 ms later, then answers `session/resume` |
| `goat` lists at once, a second MCP server is slower than the limit | Only the second server is stopped. The `goat` call works in the first turn |

`mcpServers` was never omitted: `factory_handshake.rs` sends it on new, load and resume. The token is new for each process
and valid before the process starts.

### Root cause
1. `agy` limits MCP preload to about 5 s and reports success when the limit passes. GOAT treated that success as "tools
   ready" and sent the prompt. The toolset is fixed for the whole turn.
2. GOAT's own `tools/list` spends part of that time on work it does not need. `Switches::resolve` probes the signed-in
   `codex`, `agy` and `grok` CLIs (up to 2.4 s, cached 15 s) even for the default Core listing, which never lists
   `media.*` tools. The cache is shared per data folder, so a recycled thread pays for the probe unless another caller
   refreshed it in the last 15 s. The probe alone cannot reach 5 s. It is a contributor on a loaded machine.

Limit of the evidence: 632 preloads in this Mac's GOAT logs took at most 0.98 s, so the timeout has not happened here
outside the probe. The reported machines were not inspected. `Failed to preload` in their `antigravity-acp/log` confirms it.

### The notice
The notice is written by the `agy` binary into the model's context on resume. It is not on the ACP wire: the probe recorded
every `session/update` and none carried it. `session/load` and `session/close` before exit do not prevent it. A second resume
does not add a second notice. With GOAT's existing one-shot clarification, 3 of 3 ordinary prompts were answered without
repeating the notice. So GOAT keeps the clarification and the wire filter, and this change must keep both at exactly once.

## Plan
1. **Host listing** (`goat2-host-mcp`): `tools/list` resolves the media gate only for the Full listing. Core output is unchanged.
2. **Bridge** (`goat2-acp-mcp-bridge`, new `ready.rs`): when `GOAT_ACP_MCP_READY_DIR` is set, the bridge keeps one empty file
   there, named after its process id, for as long as the agent has GOAT's tools. It creates and locks the file after a
   `tools/list` result was written and flushed, and removes it when its stdin closes. A result written after stdin closed
   never creates the file. GOAT counts only locked files, and the system drops the lock when a process dies, so a bridge
   that was killed before it cleaned up does not count. A missing folder is ignored and never made. Only a `tools/list`
   answer has a `result.tools` array, so no request ids are tracked.
3. **Engine gate** (`goat2-engine-acp`, new `engine/mcp_ready.rs`): an opt-in flavor hook, on for Antigravity only, and only
   when the built-in server is sent as stdio. The handshake makes a private folder (`private_fs::create_private_dir_all`:
   0700 on Unix, owner-only descriptor on Windows) and adds its path to that server's env once, before the first setup
   call, so every attempt in the process sends identical `mcpServers`. If the folder cannot be made, the session opens
   unchecked, as today. After setup the gate waits up to 500 ms for a locked file. If
   there is none it repeats `session/resume` for the same session, at most twice. No repeat starts or keeps
   being waited for past 20 s, and the last look for the file can add 500 ms.
   - A repeat needs `sessionCapabilities.resume`. Without it the gate never falls back to `session/load`.
   - A refused repeat (send gate) fails the start as today. Any other error keeps the first setup and goes to step 4, so
     a repeat can never retire a session or start a sign-in. A dead process fails at the next write, as today.
   - `resume_id` keeps its first value, so the preamble and the idle marker are decided as before, and the first setup's
     result is kept. The gate runs before the session id is recorded, so a refused repeat leaves the idle marker for the
     start that follows.
   - No repeat starts once `shared.stopping` is set.
   - A drop guard removes the folder, also when the handshake is cancelled.
   - Probes, text generation and sign-in runs are excluded. The waits are constants of the module.
4. **When the tools still do not load**: start anyway. The warning is kept in the session state and emitted once, with the
   first update of a turn the agent received (session metadata does not count, it can arrive before the prompt), so a turn whose prompt was refused never carries it. Refusing would block every Antigravity thread where an administrator disabled
   MCP servers. There the warning returns after every recycle. That is accepted, because it is true each time.
5. **Notice**: no behavior change. Update the provenance comment, and test that a repeated resume sends the clarification once.

Every surface reached: new, resume and stale-resume fallback in the handshake; send gate (a refused repeat stays refused);
idle marker (taken once, after the gate); native fork (separate path, unchanged); other ACP agents (hook off).

Alternative rejected: signalling from the host when it answers `tools/list`. It reports before the bridge delivers, so a list
that arrives after `agy` gave up would count as ready. It also adds host-core lines.

## Tests (red first)
- Host: a Core `tools/list` never asks for the media service; the Full listing still does.
- Bridge: the real binary creates its file only after a `tools/list` result, not after `initialize` or an error. It removes
  the file when stdin closes. Unit tests cover a late result, a killed bridge's file and a missing folder.
- Mock agent (fixture change): the Antigravity mock models a finished preload by using the bridge's own report before it
  answers setup. `GOAT_ACP_MCP_PRELOAD_MISSES=<n>` skips it for the first n setup calls. Existing assertions stay unchanged.
- Engine: idle recycle, resume with a missed preload, a second resume with
  identical `mcpServers` before the first prompt, clarification exactly once, false wire notice filtered.
- Engine: a refused repeat fails the start, and the next start still sends the clarification.
- Engine: healthy resume sends one `session/resume` (guard, passes today); a repeat that fails keeps the session; tools that never load give two repeats, one warning and a running turn.

## Audits
- Plan round 1 (independent Opus 5.6 high): FAIL, two P1. A file created after `agy` gave up counted as ready (fixed: the file
  lives only while stdin is open, backed by the shutdown-order probe). Existing tests would fail (fixed: mock fixture).
  The P2 findings on failed repeats, time and Stop, the lost warning, stdio only, cleanup and test timing are in the plan above.
  Clearing the file before each repeat was not adopted: a repeat with loaded tools lists nothing, so it would never return.
- Plan round 2 (same auditor): PASS, five P2. A killed bridge's file (now locked), the idle marker after a refused repeat,
  the warning on a refused turn and an unavailable folder are fixed. The repeated warning is accepted above.
- Code review round 1 (another independent Opus 5.6 high): FAIL, one P1 and two P2, all fixed. `goat2-host` compiles the mock
  agent's source without depending on the bridge crate, so its binaries did not build (the mock now uses the re-export in
  `goat2_engine_acp::mcp`). Session metadata could use up the warning before a refused prompt. A repeat could start after the
  time budget. The two P2 fixes have unit tests that failed first.
- Code review round 2 (same reviewer, at `ca513a7559`): PASS, one P2 left open below.

## Verification
Red first, commit `0be8f75761` (tests, mock and plan only): the bridge test, the host listing test and four engine tests failed for
the reasons above. The healthy-resume guard and all older tests passed.

Live, GOAT's engine with the shipped bridge and `agy` 1.6.3, where the first `tools/list` after the idle recycle takes 8 s:

| | First resumed turn | Next turn | Resume time |
|---|---|---|---|
| Gate off | `mcp_goat_goat_call` is not available | works | 7.3 s |
| Gate on | works | works | 8.0 s |

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test` on `goat2-acp-mcp-bridge`, `goat2-engine-acp`, `goat2-engine-cursor`, and the `goat2-host-mcp` listing tests | 1343 passed, 0 failed |
| `cargo test` on all of `goat2-host-mcp` and `goat2-host-engines` (before the review fixes, which touch neither) | 7 failed, below |
| `cargo test -p goat2-host` with `real_acp`, `antigravity_attachments`, `acp_registry` | 40 passed, 0 failed, 2 ignored (all of `real_acp` is marked ignored) |
| `pnpm check:ratchets`, `pnpm check:parity`, `scripts/check-layers.py --manifests` | exit 0, no limit changed |

The 7 failures are all `mcp::stdio_pool::tests` in `goat2-host-mcp` (request timeouts). The same 7 fail with that crate at
`origin/goat2` on the same Mac.

- NOT RUN: Linux and Windows. The file lock and the folder permissions use the standard library and `private_fs`.
- NOT RUN: a packaged app, and the machines that reported the problem.
- NOT RUN: `cargo test --workspace` and the opt-in CI jobs.

## Open
- `agy` should not answer `session/resume` with success after a failed preload, and should not announce a server restart after a
  clean exit. Neither was reported upstream.
- If the first turn after a missed load reports only session metadata, the missing-tools warning appears on the next turn, where
  the tools may be back. Only the message is wrong. Fix: clear or emit it when a turn whose prompt was written settles.
