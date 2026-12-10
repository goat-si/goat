# P3-Close-3: Web + Mobile shared core contract and state parity gate

## Goal

Close Part 3's last criterion: the core scenarios pass the same contract and state transition gate in the browser
client and on the phone, on every PR that can change them.

## Baseline & Audit Evidence

Baseline `origin/goat2` a063a02e24f (2026-12-10).

- Observed (`rg` over `.github/workflows/`): no job ran `@goat2/client`'s vitest suite (804 tests). Fast TypeScript
  checks ran only `pnpm -r typecheck` and `pnpm check:ratchets`; Web & Desktop and Mobile (full, manual) run only
  their own packages; `v1-packages.yml` runs `packages/v1/*` only.
- Observed: `scripts/goat-browser-e2e.test.ts` and `scripts/mobile-paired-e2e.test.ts` passed locally (4 and 24
  tests) but no workflow ran them. The second took 5.1 s of which 4.7 s was an uncleared 5 s grace timer in
  `stopProcess` (`scripts/mobile-paired-e2e.ts`), which also held the real script open after its host exited.
- Observed: the existing shared-scenario pattern (#5058, `@goat2/client/testing/embeddedScriptTokens`) ran its web and
  phone halves only in the opt-in or full Web and Mobile jobs.
- Inferred from code, then observed red: the two live-html fence readers differed. The web
  (`apps/web/src/v1/seam/components/chat/liveVisualShell.ts`, GOAT 1's grammar from
  `packages/v1/shared/src/htmlRender.ts` parseLiveHtmlFenceMeta) read a bare `title=Report` and kept padding or a blank
  title; the phone (`apps/mobile/src/features/threads/liveVisualBlocks.ts`) dropped a bare title and trimmed.

## Decisions

- One scenario list in `packages/goat2-client/src/testing/coreParityScenario.ts` (export
  `@goat2/client/testing/coreParity`): (a) send, stream and settle, (b) needs-you open, answer and badge clear,
  (c) reconnect replay and reset without repeated lines or characters, (d) artifact capabilities (`host_status`
  remoteArtifacts) and live visual fence meta. Each surface plugs in its production folds: the web the shared host store
  `apply` with its Outbox and HostClient's accepted-key rule, `goat2InboxFeed`, `parseLiveHtmlFenceMeta`; the phone
  the client-runtime goat2 `threadProjection` folds with `projectGoat2Thread`'s accepted-key tracker,
  `projectGoat2DecisionItem` and `splitLiveVisualBlocks`. (a) to (c) passed on both surfaces before any fix.
- Fence meta: GOAT 1's grammar (bare titles count) plus the phone's density=compact flag and trimming, in
  `packages/goat2-client/src/liveVisualFence.ts`; both surfaces call it.
- CI: Fast TypeScript checks runs the `@goat2/client` suite plus the web and phone parity files (about 4 s locally,
  warm); Repo Hygiene runs the two e2e harness tests with Node built-ins (0.5 s after the timer fix).

## Commits

- 23089ba7846 test: shared scenarios and the web and phone adapters, red on the fence meta case (web: padded and blank
  titles; phone: bare title).
- 88b30bd6fc5 fix: one fence reader in `@goat2/client`, used by both surfaces.
- Follow-up commit on the same branch: CI wiring, the `stopProcess` timer, docs.

## Verification

Recorded in the PR body with the exact head; the lane report repeats it.

NOT RUN: the hosted Fast TypeScript checks and Repo Hygiene jobs on the PR head until the PR is opened.
