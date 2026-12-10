# OpenCode 2 session slice (v2-session)

Branch `goat2_opencode_native_v2session`. Ports `apps/engine-helper/src/engines/opencode2/`
`session.ts` to `crates/goat2-engine-opencode/src/v2/session/` (state, consume, route, requests,
turns, settle, control, api, mcp, approval; every file under 1000 lines) together with
`events.ts` (`src/v2/events.rs`), `goatEntry.ts` (`goat_entry.rs`), `project.ts`
(`project.rs`), `attachments.ts` (`attachments.rs`), `capabilities.ts` (`capabilities.rs`,
`Backend::live_capabilities`) and `timing.ts` (`timing.rs`), reached from `crate::v2::start`.

Decisions:

- `crate::v2::start` opens the runtime with `session: true` (the owned server joins the session's
  memory scope, `MemoryLimit::Own`), registers `Runtime::redaction_secrets` with
  `Sink::add_secrets`, and returns the session with `unread_steers_cancelled_on_exit() = true` and
  the runtime's process group.
- The session closes through the runtime's `Closer` (the TS `runtime.close()`) and watches
  `Runtime::failure`, which reports only the server's own exit (session.ts:145), so a close never
  reads as a crash.
- An event that is not JSON fails the stream inside the runtime (`next_value`), which allows the
  reconnect the TS pump made after the SDK decoder's `MalformedResponse`.
- Redaction of streamed text is the core sink's job (the TS `safeHost`); the session test drives
  `crate::v2::start` with the real `EventSink` and fails if `add_secrets` is dropped.
- `capabilities.rs` keeps one native-goals check, `supports_native_goals` (from the I/O slice): it
  matches the TS regex by hand (ASCII digits, no line break in a build suffix, no overflow).
- Not ported on purpose: the TS outer `catch` messages "OpenCode 2 event processing failed",
  "OpenCode 2 continuation event processing failed" (session.ts:801, 881) and "OpenCode 2 could not
  restore a background request" (session.ts:364). They only fire when `route`/`openForm` throw
  unexpectedly; the Rust `route` is infallible by type and `open_form` handles its own failures
  with the TS messages, so these paths cannot be reached.

Scenario coverage (TS test file -> Rust tests): `opencode2-session.test.ts` 43 ->
`session_tests`, `session_more_tests`, `session_rest_tests`, `redaction_tests` (all 43, plus
extra stream-loss and newer-server MCP cases); `opencode2-session-wakes.test.ts` 43 ->
`wakes_tests` + `wakes_reconnect_tests` (43); `opencode2-session-recovery.test.ts` 29 ->
`recovery_tests` + `recovery_resume_tests` (29, plus provider-failure classification and resume
refusing unowned active work); `opencode2-events.test.ts` 11 -> `events_tests` (the redaction case
asserts suffix streaming, redaction itself is the sink's); `opencode2-project.test.ts` 7 ->
`project_tests`; `opencode2-attachments.test.ts` 4 (5 with the start/steer pair) ->
`attachments_tests`; `opencode2-policy-and-shutdown.test.ts` (3 OpenCode 2 cases) and
`withdraw-memory.test.ts` (7 OpenCode 2 cases) -> `policy_tests` + `goat_entry_tests`.

Verification on the merged tip (lead branch and `goat2_opencode_native_v2io` merged):
`cargo test -p goat2-engine-opencode` 462 passed, 0 failed (1 + 1 live tests ignored);
`cargo fmt -p goat2-engine-opencode -- --check` clean; `python3 scripts/check-layers.py
--manifests` 0 violations. `cargo clippy -p goat2-engine-opencode --all-targets -- -D warnings`
fails on `dead_code` only, none of it in this slice's files (`seam.rs`, `sink.rs`,
`runtime/http.rs`, `v2/runtime.rs` stream helpers the session does not need).

NOT RUN: a live OpenCode 2.x session turn (the ignored live tests cover probe and text generation);
Windows; a 50-run load proof (the session tests start no child process: an in-process axum double
and injected timers).
