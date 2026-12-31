# Empty chat recovery after a Workspace refusal

## Goal
Let someone whose AI accounts cannot receive Google Workspace data start a separate local chat
without copying anything they said in the protected chat. Keep the original chat available.

## Audit and decisions
- FIX-7625 started at `origin/goat2` `ebfcb0ba2d80caa34db1fedb7242155d744b4a15`.
  Issue #7625 reports a blocked Grok chat, a consent that could not be saved, and Problem Report CORS.
  The latter shipped in #7669 (`743a60d06a`). Both report formats and both Support Share formats
  use the guarded preflight in `crates/goat2-host-ws/src/{problem_report_http,support_share_http}.rs`.
- Reading that base, `crates/goat2-host-ports/src/core/workspace_data.rs:387` checks the whole
  history, including a side chat’s parent. The actor checks the selected model before starting
  (`crates/goat2-host-core/src/core/actor/started/turn_model.rs:125`). A held input blocks a switch
  (`crates/goat2-host-core/src/core/actor/clear_session.rs:21`). A new message alone cannot establish
  that earlier content is safe to send.
- Observed with a synthetic Grok hold in the desktop renderer. The generic refusal went unrecognized
  in `apps/web/src/workspace-transfer/workspaceRefusal.ts:36`. The dock blamed the engine and
  the timeline reported a provider error. The existing consent prompt at `WorkspaceRefusalNotice.tsx:57`
  used snapshot presence even when the host had no account fingerprint.
- The host starts an independent thread with no input when text is absent
  (`crates/goat2-host-core/src/core/commands/execute_0_1.rs:716-746`). Keep only the current model,
  provider instance and known runtime mode. GOAT 1 at `bd37d35b333b` also kept model choice
  separate from a used draft (`apps/web/src/hooks/useHandleNewThread.ts:211,317`).

## Implementation and verification
The renderer change is `2f499749ad4a60dcda4f6ce8eaaedce1ef11db5e` on the FIX-7625 branch.
Both composers use the existing local thread opener. The notice builds the start request from
the three selected values. It never copies free-form options, conversation text, a title, files,
pending requests, project or parent information. A host snapshot without a matching consent
identity cannot offer Allow. A blocked provider stays blocked.

- Observed before editing production code on the base above.
  `pnpm --filter @goat2/web test src/workspace-transfer src/timeline/projectThread.test.ts`
  failed 5 cases and passed 70. The same scope passed 75 after the fix, then 77 including
  repeated clicks, late navigation, remote ownership and an unknown access mode.
- Observed on this implementation. `cargo test --locked -p goat2-host-ws --lib problem_report_http`
  passed 7 tests. `cargo test --locked -p goat2-host-core --lib -- google_transfer_tests workspace_taint::access_tests`
  passed 32. These suites exercise the unchanged host boundaries.
- The browser with a synthetic host log showed the legacy engine failure on the base. Clicking the
  new action opened a blank Grok thread in the original supervised mode. Checked light and dark,
  including a 768-pixel window. The PR handoff carries the final checks and captures.
- NOT RUN: packaged Electron on macOS or a live Google account. The browser scenario uses the
  existing demo host. No permission, transfer policy or stored chat changed.

## Independent review and follow-up
Review of `793bf903cb95d59d2f55d2652bb71637ca33b825` found that the access mode shown in a
composer could be newer than its card. It also found a bot refusal without structured details
and an older switch refusal that could hide the current held message. The affected cases failed
four times across the regular and compiler-enabled suites before the fix.

At `f05f03efb00e03d601d14e040c0b177d18ac0a5c`, both composers wait for the selected account,
model and access mode to settle before enabling the empty start. A text-only bot refusal uses the
account named by the attempted switch. The current hold takes priority and its consent never
retries an unrelated switch. The command below passed 26 tests with zero failures or skips.

```sh
pnpm --filter @goat2/web test src/bot-home/BotChat.test.tsx src/workspace-transfer/WorkspaceTransfer.test.tsx src/providers/ModelChip.resets.test.tsx --maxWorkers=1
```

The compiler check on `14255dfa33` rejected a parameter default that read the engine selection.
Both composer props are required at `b6098fb129`. Another review identified a deferred bot
switch that prevented consent for the current hold. With that scenario added, the command
below went from one failure to 12 passes. Only a fresh start waits for the displayed and
committed selections to match. The original account can still receive its own verified consent.

```sh
pnpm --filter @goat2/web test src/workspace-transfer/WorkspaceTransfer.test.tsx --maxWorkers=1
```
