# Bot chat questions and system inputs

Base `02c9b890c6` includes #5987. The owner reported that iPhone Bot chat omitted a question visible in Inbox and drew the host's answer as a user message.

## Plan and audit

Astra and Grok identified the caller-run question item, runless opening, `request.resolved` lifecycle and system attribution. Both passed the amended plan. See `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/attachments_requests.rs:276` and `crates/goat2-host-core/src/core/actor/resolve.rs:428` at the base. GOAT 1 parity is recorded in `docs/PROVENANCE.md:2360`.

## Implementation and checks

The web dock already answered a runless question in the base test. Its timeline and queue exposed transport text. Mobile lacked a composer slot and lost agent attribution on provider echo. RED on the base covered both apps and shared projection. The two new mobile row tests failed before the change, as did the four Chromium cases. An extra regression first reproduced an agent echo attributed to the user.

The mobile route composes the Inbox controls with the active thread's own pending requests. A live resolution removes the question even while the feed catches up. The shared classifier lives in `packages/goat2-client/src/botInputNotice.ts` to respect the client-runtime migration budget. Web normalizes before timeline rendering and filters the queue. Mobile projects event rows before either feed. The focused tests include both submit directions, failed retry, matching thread ids on different environments and human lookalikes. Web and desktop-mode Chromium captures use the same renderer in both themes.

NOT RUN: Release Hermes iOS simulator before and after, assigned to the coordinator.

## Verification and code review

On `e1ab51c88b`, `pnpm typecheck`, `pnpm lint:oxlint`, `pnpm check:i18n` and `pnpm check:ratchets` passed. `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings. The focused runs passed 3 client, 83 runtime, 203 mobile and 104 web tests. The Chromium test captured the real web and desktop-mode composer in both themes. The separate Web Inbox and chat run passed 153 tests, with overlap. No Rust files changed.

Astra identified a main-chat notice crossing into a task that shares the history. Before the correction, `pnpm --dir packages/client-runtime test rowsCrossThread` failed the task isolation case and `pnpm --dir packages/goat2-client test botInputNotice` failed both pasted tools-note cases. Both passed after gating events by task and honoring human attribution. `pnpm --dir apps/web test BotChatCleanView` passed all 12 cases including an actual paste. The extra mobile session, approvals, native feed and answering run passed 80 tests.
