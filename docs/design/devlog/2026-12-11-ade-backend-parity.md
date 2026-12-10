# Backend parity: always-load hints, ACP turn starts, destructive shortcuts, short secrets

## Goal

Close four backend gaps found when comparing GOAT 2 with other agent workbenches:

1. Eager GOAT MCP tools carry every client's always-load `_meta` key, so clients that read
   `antigravity/alwaysLoad` load the core tools up front like those that read `anthropic/alwaysLoad`.
2. The ACP driver reports GOAT-started turns (`EngineSession::reports_turn_started`) only where it
   really sends `EngineEvent::TurnStarted` before the turn's output (E-RACE).
3. Computer use refuses destructive key chords unless the agent passes `{ destructive: true }`
   because the person asked, and refuses Safari and Orion web app shims.
4. Direct CDP masks password and secure-text values of every length, including 1-8 characters.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `bec0cc128d7` (observed).
- Observed before: `crates/goat2-host-mcp/src/mcp/listing.rs` and `server_handler.rs` set only
  `anthropic/alwaysLoad`; the ACP session never overrode `reports_turn_started` (default false) and
  sent `TurnStarted` only for continuations (`crates/goat2-engine-acp/src/engine/session_engine.rs`);
  the desktop guard had no chord check and `desktop/browser_surface.rs` `is_browser` does not list web
  app bundle ids (`com.apple.Safari.WebApp*`, `com.kagi.kagimacOS.WebApp*`);
  `direct_cdp/js/sensitive_values.js` skipped values shorter than 3 characters and `direct_cdp/redact.rs`
  `clean()` replaced secrets shorter than 4 bytes only when they were the whole text.

## Decisions

- MCP: one helper (`listing.rs` `always_load_meta`) sets every key in `ALWAYS_LOAD_META_KEYS` on the
  core pair, `goat_screen_run` and `goat_run`; Remote MCP shares `listed_tools`.
- ACP turn start: ACP has no separate start acknowledgement, so the start point is the
  `session/prompt` write. The writer (`send_gate.rs` `write_lines`, hook built in
  `shared_prompt.rs`) sends `TurnStarted` under the session state lock right before writing a turn
  that carries a run id. A start GOAT already stopped gets no event and its prompt is withdrawn
  (`Sent::Withdrawn` -> `PromptNotSent::Stopped` -> declined as stopped, not as a memory refusal). A
  stop after that point ends the turn as usual. The host's stop during a start names no turn
  (`interrupt("")`, `crates/goat2-host-core/src/core/actor.rs` `await_start_with_stop_watch`): it marks
  the start in flight (`State::starting_stopped`), so a turn not yet registered is declined and a
  prompt not yet written is withdrawn; the sign-in wrapper records it and passes that record to the live start, which reads it under its state lock when it marks
  itself in flight (so a stop on either side of the hand-over stops the start); a new start clears the
  record, so a late stop never stops the next turn. Goal-control resume opens a start gate for engines that report turn starts; ACP answers
  goal control `Unsupported` and the error closes that gate at once.
- SDK: the helper driver learns its turn id only in its reply and Pi can reject a start after the
  prompt is written, so both keep `false` with the reason in a comment. `src/muse/` is untouched.
- Shortcuts (`desktop/guards/shortcuts.rs`): quit, log out, lock, force quit, restart or shut down,
  `alt+f4`, `ctrl+alt+delete` (every Delete spelling: `delete`, `forward_delete`, `del`,
  `KP_Delete`) and `ctrl+shift+escape` are refused with `permission_denied` /
  `destructive_shortcut_requires_flag`, with strict input guards on or off; extra modifiers never
  bypass it. `destructive: true` is stripped before the driver call; the screen-cell prelude forwards it
  for app targets only (tabs ignore it like `send`).
- Web apps (`desktop/webapp_shim.rs`): refused with `unsupported` / `webapp_shim_unsupported` on bind,
  launch, approval and input; the plain browsers are not matched.
- Short secrets: values of password and secure-text fields are collected at any non-blank length
  (values that are sensitive only by a hint or autocomplete keep the 3-character floor). Secrets under 4
  bytes are masked as whole words in `clean()`, `matches_secret` and the dynamic redactor; longer ones
  anywhere. A short secret is not masked inside a longer word: `about` -> `[REDACTED]out` would reveal
  it. Blank values mask nothing.
- Agent guidance: `crates/goat2-host-skills/src/skills/builtin/guides.rs` names both refusals and when
  to pass `destructive: true`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ade_backend_parity` | backend parity lead | items 1-4 | see PR (2026-12-11) |

## Verification Proofs

Observed on the branch head (macOS arm64):

- Red before each fix: `eager_tools_carry_every_client_always_load_key` (second always-load key missing);
  `turn_started_precedes_immediate_output` (0 TurnStarted, expected 1);
  `a_stop_during_a_start_withdraws_the_prompt_when_its_permit_comes` (start `Accepted`, prompt written);
  `shortcut_shim_tests` quit and web app cases, then the `del` direct and batch cases;
  `app_press_forwards_destructive_approval_and_rejects_non_boolean` (option read as a target);
  `short_secret_in_text_and_screenshot`, `short_sensitive_values_redact_without_shredding_words` and the
  sensitive values collector check.
- `cargo test -p goat2-host-mcp` 242 passed; `cargo test -p goat2-engine-acp` 930 passed;
  `cargo test -p goat2-host-engines acp` 19 passed; `cargo test -p goat2-engine-sdk --lib` 115 passed;
  `cargo test -p goat2-host-cua --lib` 0 failed (7 ignored on the base); `cargo test -p goat2-screen-cell`
  177 passed; `cargo test -p goat2-host-skills` 57 passed; `cargo test -p goat2-host-screen --lib
  direct_cdp` 94 passed, with the Chromium-backed observe/evaluate case run, not skipped.
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` on the seven touched crates: clean.
- `pnpm check:ratchets`, `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD`,
  `git diff --check`: see the PR body for the head they ran on.
- Independent review: `gpt-6.1-terra` (high). Round 1 -> two P1 (a stop during an ACP start did not
  withdraw the prompt; `del` bypassed the chord guard), both fixed with red-first tests. Round 2 -> one P1
  (a stop could fall between the sign-in session's check and the live session marking its start) and
  one P2 (wording in this entry), both fixed: the sign-in session records the stop and the live start
  reads that record under its state lock (`start_turn_stoppable`).
  `a_signin_start_stopped_while_the_agent_starts_writes_no_prompt` covers a stop while the agent starts
  and a late stop that must not stop the next turn; with the record not passed it fails (`Accepted`).
- NOT RUN: goat2-host-device tests (not touched; not run on this machine by owner rule); a packaged-app
  run of the shortcut and web app refusals against a real Safari web app; full CI `lane=full`
  (batch-only by policy); post-merge run on Linux/Windows. The instant between the sign-in session's
  hand-over and the live start marking itself in flight is closed by the shared record (reasoned from the
  lock order), not reproduced by a timed test.
