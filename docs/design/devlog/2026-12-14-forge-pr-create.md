# Open PRs using the thread host

On 2026-12-14 the owner reported connector permission failures. Observed on
`goat/5b4afbc5` at `344f96a0a0f350b6954dc5b09d8d3600bc4ba80a` after fetch,
`crates/goat2-host-mcp-dispatch/src/mcp/extra_dispatch.rs:68-90` routes reads,
links and actions only. The driver exists in
`crates/goat2-host-forge/src/forge/git_actions.rs:125-209`.
GOAT 1 at `916b5ccc1b2`, `packages/source-control-github/src/server/GitHubSourceControlProvider.ts:932-958`,
posts through its resolved provider. Reuse the current pinned driver and avoid
the stacked action's push. See [the design](../forge-pr-create.md).

Observed a clean starting tree and passing disk preflight and frozen pnpm install.
NOT RUN: implementation checks and independent reviews at this design checkpoint.

## Audit and implementation

- Design `983a9d3718` gained a returned head check in `049cb28e6e`. Independent
  Gate D-1 identified one P1 in credential selection. At `20a9bf3b3e`, the
  re-audit by Codex gpt-6.3-astra high/default passed with 0 P0 and 0 P1.
  A request-scoped credential, fresh identity check and dispatch fence keep
  a login change from redirecting an approved write.
- Observed RED with `cargo test --locked --no-fail-fast -p goat2-host-mcp-dispatch -p goat2-host-core --lib pr_create`.
  The Plan test failed at missing dispatch and the create-only prompt lacked
  guidance. The existing action baseline passed. One subsequent integration
  build overlapped an incomplete forge edit and failed to parse.
- The create path checks access before receipt lookup. It resolves mutable
  defaults and checks approval only on a miss. Release on human handoff allows
  a same-key retry. An indeterminate POST retains the key. The confirmed PR
  survives a link failure, as in GOAT 1 `916b5ccc1b2`,
  `apps/server/src/git/linkCreatedPullRequest.ts:47-50`.
- Surface audit at `344f96a0a0` found shared dynamic tool labels in
  `apps/web/src/timeline/messages-timeline/workEntryLabels.ts` (desktop uses
  the web renderer) and `apps/mobile/src/lib/threadActivity.ts:385`.
  Host-supplied details render in
  `apps/web/src/components/chat/ComposerPendingApprovalPanel.tsx:82-87` and
  `apps/mobile/src/features/threads/PendingApprovalCard.tsx:202-217`. No
  client runtime change is needed.
- Observed during integration: `pnpm -r typecheck` exited 0 and
  `pnpm check:ratchets` exited 0 with 15,095 prompt bytes, 91,487 host-core
  lines and synchronized catalog mirrors. No ceiling changes.

## Local evidence before publication

The host fixture tests in `b5c7f9e027` exercise the real router with a fresh
service per call. The forge change is `e3d96eaaf1`, the generated surface
`5891640946`, the receipt policy `e42fcae22a` and dispatch `e6aa7d853b`.
Before connecting dispatch, `cargo test --locked -p goat2-host-mcp-dispatch --lib pr_create_tests`
reported 9 failed. With the handler wired, `cargo test --locked -p goat2-host-mcp-dispatch --lib pr_create`
reported 10 passed, 0 failed. The tests include replays after detaching HEAD or
failing the second link store, uncertain POST, changed approval targets,
ownership, missing refs, duplicate details and Plan refusal. The router worker
reported 5 red receipt tests before implementation and all 318 router tests
passing afterward. The driver worker reported 2 red tests followed by 8 green
focused tests covering credential drift, permissions and response identity.

After clarifying link and watch instructions, the prompt snapshot tests passed
(3 tests) and `pnpm check:ratchets` at `e6aa7d853b` measured 15,124 / 15,129
bytes and 91,490 / 91,495 lines with catalog codegen in sync.
`cargo fmt --all -- --check` passed. The exact publication SHA and final
verification and review results belong in the delivery report.

NOT RUN: live provider mutations during tests. All new integration fixtures
use isolated test data, local Git and injected drivers or a fake CLI.
