# P13-3: runtime-overrides teardown, 40 -> 0

## Goal

Part 13 slice P13-3 (lane brief; no PRD file on the lane machine): continue P13-2 (#5547, 64 -> 40) and empty
`apps/web/src/runtime-overrides/`. Every remaining file gets a real home: pure modules move to the web kit
(`apps/web/src/lib/`, L2-kit, which may not import the shell), the device stream stack moves beside the WebGL renderer
it draws with in the shell's `device/` folder, the `goatBot` re-export barrel is deleted for the package modules it
re-exported, and one pure helper moves into `@goat2/client`. The `web-runtime-overrides` ceiling then drops to 0 and the
folder becomes a retired path, so nothing can come back.

Done means: `web-runtime-overrides` 0/0; `deep-relative-package`, `frontend-layer-allowlist` and
`client-runtime-nonshim-prod-files` lower; `v1-seam-pkg-v1-imports` and every other ratchet do not rise; no new
frontend layer allowlist entry; the unwired-seams audit count does not rise; the entry bundle does not grow; the web app
behaves as before.

## Baseline & Audit Evidence

- Built on `origin/goat2` `a99696f0cc` (2026-12-13, includes #5547 and #5582). Class C3: the web app, the export maps of
  `@goat2/client` and `@goat2/client-runtime` (both private workspace packages; mobile consumes them), one lifted
  `client-runtime` file turned into a re-export shim, and the ratchet and layer config.
- Observed (`node scripts/check-ratchets.ts` on the base): `web-runtime-overrides` 40/40, `deep-relative-package` 62/62,
  `v1-seam-pkg-v1-imports` 106/106, `frontend-layer-allowlist` 1943/1943, `client-runtime-nonshim-prod-files` 464/464.
- Observed: the 40 production files (plus five tests) are all `seam` entries of `apps/web/v1-lift-manifest.json`; 131 web
  files name the folder (173 specifier sites). Since Stage 3 PR-6 it is a plain folder: no alias resolves into it.
- Observed: 16 relative import sites in the folder land in `packages/` (`stream` 3, `clock` 2, `providerSkills` 2,
  `filesystem` 1, `decisionInbox` 2, `goatBot/index` 4, `threadLinks` 2). Every target has a package subpath except
  `client-runtime` `goatBot/face.ts` and `device/homeButton.ts`.
- Observed: three files import the shell: `device/frame.ts` (`device/webglFrameRenderer`), `state/attachments.ts` (the
  `ComposerThreadTarget` type from `composerDraftStore`), `state/pullRequests.ts` (`export * from` the shell's
  `state/pullRequests`; its one importer, `components/ThreadStatusIndicators.tsx`, reads only
  `pullRequestDetailToVcsStatus`). The rest import only `@goat2/contracts`, `effect`, `@goat2/client`, the lifted
  packages and each other.
- Observed: `@goat2/client` depends only on `@goat2/contracts-rs` (no `effect`, no `@goat2/contracts`, no DOM;
  `packages/goat2-client/README.md`), so the effect atoms and Schema settings cannot move there. "Zone A/B" is not defined
  in the repository; this slice reads it as "pure, platform-neutral L1 code".
- Observed: `client-runtime` `goatBot/faceHead.ts`, `faceMotion.ts` and `pullRequestChips.ts` already re-export
  `@goat2/client/bot-face-head`, `bot-face-motion` and `bot-pull-request-chips` (Cut 2B); only `face.ts` (the face state
  engine: `goatBotFace`, `advanceGoatBotFace`, `goatBotFaceKey`, `goatBotRowReadingUntil`, the input types) is
  `client-runtime` code. `client-runtime` `clock.ts` is `export * from "@goat2/client/clock"`.
- Observed: kit files import the folder today, each a frozen kit -> shell allowlist site: `hooks/useNowMinute.ts`,
  `hooks/useDeadline.ts`, `lib/tickTextContent.ts` (clock), `lib/attachmentUploadQueue.ts` (assets, attachments),
  `lib/diffFileContents.ts`, `hooks/useSettings.ts`, `hooks/useProjectGroupUpdate.ts` (runtime): 8 sites.
- Observed: `face/BotFaceV1.tsx`, `face/faceShell.ts` and `face/useBotFace.ts` are manifest seam files that reach the face
  engine only through the `goatBot` barrel; naming `@goat2/client-runtime/goatBot/face` makes each count in
  `v1-seam-pkg-v1-imports` (+3, barrel -1).
- Observed: `client-runtime` `providerWorkspaceRefreshKey.ts` (21 lines) is pure: one function over five
  `ServerProvider` fields (a type-only `@goat2/contracts` import).

## P: plan

Batches, each its own commit (`git mv`, then only the lines a move needs):

1. `goatBot/index.ts` deleted. The lifted `components/goatBot/GoatBotFace.tsx` and `GoatBotPullRequestChips.tsx` and the
   face tests import the Cut 2B homes (`@goat2/client/bot-face-head`, `bot-face-motion`, `bot-pull-request-chips`); the
   three face seam files import a new additive subpath `@goat2/client-runtime/goatBot/face`.
2. `providerWorkspaceRefreshKey` moves to `@goat2/client` (`src/shared/providerWorkspaceRefreshKey.ts`, subpath
   `./provider-workspace-refresh-key`, a structural `ProviderCatalogSource` with the five fields' contract types, same
   body); the `client-runtime` file becomes `export * from` it (the Cut 2B pattern), so mobile and the package's callers
   keep their path and behavior. A unit test in `@goat2/client` pins the key; a test in `client-runtime` pins that its old
   path re-exports the same function (`@goat2/client` may not import `client-runtime`, tests included:
   `scripts/lib/ratchet-client-core.ts`).
3. Providers (20) -> `lib/providers/<name>/` (`core`, `acp-registry`, `claude-cloud`, `cursor`, `devin-cloud`, `fx`,
   `grok`, `muse`, `opencode`, `pi`), same file names; the clients import `../core/client.ts`.
4. Client-state seams -> `lib/`: `state/runtime` -> `atomCommands`, `state/assets` -> `assetUrl`, `state/attachments` ->
   `attachmentUpload` (the draft target becomes a type parameter, no shell import), `state/connections` ->
   `environmentCatalog`, `connection/index` -> `environmentConnection`, `connection/presentation` ->
   `environmentPresentation`, `state/decisionInbox` -> `decisionInboxAtoms`, `state/threadDetail` -> `threadDetailAtoms`,
   `state/threadRequests` -> `threadRequests`, `state/threads` -> `threadState`, `state/filesystem` -> `filesystemBrowse`,
   `state/review` -> `reviewScopes`, `state/pullRequests` -> `pullRequestVcsStatus` (the unused shell re-export dropped),
   `providerSkills` -> `providerSkills` (`@goat2/client/clock`, `@goat2/client/provider-workspace-refresh-key`),
   `clock` (+ test) -> `clock` (`@goat2/client/clock`), `shared/threadLinks` -> `threadLinks`
   (`@goat2/shared/threadLinks`), and P13-2's open gap `src/markdownPipeline.ts` -> `lib/markdownPipeline.ts`.
   The `lib/` names say what the module is; the same-named shell modules in `src/state/` (v1 `apps/web/src/state`) stay.
5. Device stack -> the shell's `device/` beside `webglFrameRenderer.ts` and `hevcStreamClient.ts`: `frame.ts` (+ test),
   `stream.ts` (+ three tests), `stream.testkit.ts`; `stream.ts` names `@goat2/client-runtime/device/duo-control`,
   `device/hub-access` and a new additive `device/home-button`.
6. Guards: `web-runtime-overrides` 40 -> 0 and `apps/web/src/runtime-overrides` added to `check-web-flat.mjs`'s retired
   paths (a test proves a file there fails); `MIGRATED_LIFT_SEAM_FILES` and the `ratchets.test.ts` pins follow the four
   moved lift files (`device/frame`, `device/stream`, `lib/providerSkills`, `lib/decisionInboxAtoms`); the manifest, the
   unwired-seams baseline keys (`--update-baseline`, count unchanged), `scripts/surface-parity.json`, PROVENANCE and
   CREDITS rows follow the moves; `--prune` the allowlist; `--lower` the ceilings.

Expected ceilings: `web-runtime-overrides` 40 -> 0, `deep-relative-package` 62 -> 46, `frontend-layer-allowlist`
1943 -> 1935, `client-runtime-nonshim-prod-files` 464 -> 463, `v1-seam-pkg-v1-imports` 106 -> 106 (`clock`,
`providerSkills`, `goatBot/index` leave it; the three face seam files join it).

Acceptance and the command that proves each:

- Countdown, no rise: `node scripts/check-ratchets.ts` (exit 0, the ceilings above, no other ceiling changed).
- No new layer violation, allowlist only lower: `pnpm check:frontend --changed origin/goat2`.
- Manifest real, folder retired: `node apps/web/scripts/check-web-flat.mjs`, `node --test apps/web/scripts/check-web-flat.test.mjs`.
- Types and lint: `pnpm -r typecheck`, `pnpm lint:oxlint` on changed files, `node scripts/check-discipline.ts origin/goat2 HEAD`.
- Unwired seams not up: `node scripts/audit-unwired-seams.ts`; surface parity: `node scripts/check-surface-parity.ts`.
- Behavior: web unit (`unit`, `unit-compiled`) on every changed test and its folders, Chromium browser suites for device,
  face, markdown and inbox; `@goat2/client` and `client-runtime` tests for the moved helper; GOAT 1 lift pin tests green.
- Bundle: `pnpm --filter @goat2/web build`, `node apps/web/scripts/check-entry-bundle.mjs`, entry closure base vs head.
- Renames: `git diff -M --summary origin/goat2` reports every move as a rename.

## A: design audit

Round 1 on `6f34755cf2` (Codex `gpt-6.1-terra` xhigh, read-only): FAIL, one P1. Dispositions:

- P1 (fixed in the plan, item 2): the re-export test sat in `@goat2/client`, which may not import `@goat2/client-runtime`
  even from tests (`scripts/lib/ratchet-client-core.ts:39-42`), and `client-runtime` already depends on `client`. The
  helper's unit test stays in `@goat2/client`; the re-export identity test moves to `client-runtime`.
- Checked by the gate (static reading, no runs): the `pullRequests` seam has one importer, which reads only the
  converter; no phone feature or kit file imports `frame`/`stream`; the retired-path existence check catches any file in
  the folder. Two claims were predictions until the build checked them: the structural provider type keeps assignability
  if its optional fields keep the contract's types, and `v1-seam-pkg-v1-imports` stays 106 if the manifest moves with the
  files (round 2 P2, wording fixed here; both confirmed in C below).
- Carried into the build: the GOAT 1 pin tests hash normalized source, so any pinned file whose import line changes gets
  a narrow, documented normalization (checked by running every pin test).

Round 2 on `41547d4f0f`: PASS (the P1 resolved, no new P0/P1; one P2, the wording above).

## B: build

Commits on `a99696f0cc`: `675578f191` goatBot barrel, `ae3f0e4c8d` refresh key into `@goat2/client`, `ef3b173999`
providers, `22fbb6bff6` client state to `lib/`, `083efe4fee` device stack, `338750a50c` guards and ceilings. A scripted
mover rewrote every specifier that resolved to a moved file (alias or relative style and the `.ts` suffix kept as
written, moved files' own relative imports recomputed), then ran `git mv`; manifest entries and full repo paths in the
side lists followed the same map. `git diff -M --summary origin/goat2`: 51 renames (35 at 95-100%, the six-line provider
`client.ts` files 79-87% for their one import line, `frame.ts` 85% and `pullRequestVcsStatus.ts` 83% for header lines),
one deletion (`goatBot/index.ts`), four new files (the `@goat2/client` helper, two tests, this devlog).

| From `apps/web/src/runtime-overrides/` | To |
|---|---|
| `provider-<name>/{client,settings,omoClient,omoSettings}.ts` (20) | `lib/providers/<name>/` (`provider-` prefix dropped) |
| `client-runtime/state/runtime.ts` | `lib/atomCommands.ts` |
| `client-runtime/state/assets.ts` | `lib/assetUrl.ts` |
| `client-runtime/state/attachments.ts` | `lib/attachmentUpload.ts` |
| `client-runtime/state/connections.ts` | `lib/environmentCatalog.ts` |
| `client-runtime/connection/index.ts` | `lib/environmentConnection.ts` |
| `client-runtime/connection/presentation.ts` | `lib/environmentPresentation.ts` |
| `client-runtime/state/decisionInbox.ts` | `lib/decisionInboxAtoms.ts` |
| `client-runtime/state/threadDetail.ts` | `lib/threadDetailAtoms.ts` |
| `client-runtime/state/threadRequests.ts` | `lib/threadRequests.ts` |
| `client-runtime/state/threads.ts` | `lib/threadState.ts` |
| `client-runtime/state/filesystem.ts` | `lib/filesystemBrowse.ts` |
| `client-runtime/state/review.ts` | `lib/reviewScopes.ts` |
| `client-runtime/state/pullRequests.ts` | `lib/pullRequestVcsStatus.ts` |
| `client-runtime/providerSkills.ts` | `lib/providerSkills.ts` |
| `client-runtime/clock.ts` (+ test) | `lib/clock.ts` |
| `shared/threadLinks.ts` | `lib/threadLinks.ts` (and `src/markdownPipeline.ts` -> `lib/markdownPipeline.ts`) |
| `client-runtime/device/{frame,stream,stream.testkit}.ts` (+ four tests) | `device/` |
| `client-runtime/goatBot/index.ts` | deleted: `@goat2/client/bot-face-{head,motion}`, `bot-pull-request-chips`, `@goat2/client-runtime/goatBot/face` |

RED -> GREEN, each run on the head with the base file swapped in and restored:

- `packages/client-runtime/src/providerWorkspaceRefreshKey.test.ts` "is @goat2/client's function under the package's old
  path" (`pnpm exec vp test run`): with the base file it fails (`Object.is` on two functions), with the shim it passes.
- `apps/web/scripts/check-web-flat.test.mjs` "the retired runtime-overrides folder may not come back, test files
  included": failed on the checker without `RETIRED_FOLDERS` (no problem reported), passes with it.
- The ceilings (0, 46, 1935, 463) fail on the base's 40, 62, 1943, 464 and pass on the head. No ceiling rose and no
  test was loosened; the seven pruned allowlist entries were STALE (their sites were the kit's imports of this folder).

Decisions made in the build:

- `check-web-flat.mjs` gets its own `RETIRED_FOLDERS` list with a Part 13 message, since `RETIRED_PATHS` documents the
  Stage 3 lift plumbing.
- The unwired-seams baseline renames only the two `stream.testkit` keys. `--update-baseline` would also re-sort all 254
  items and lock in a base-side gain (`V1ThreadTerminal.tsx#V1ThreadProjectScripts`, removed before this branch), a
  192-line diff another lane can take.
- Only this slice's four ceilings change; `--lower` would also lower Rust and prompt ceilings other lanes improved.

## Open Gaps

- The face state engine (`client-runtime` `goatBot/face.ts`) stays a lifted package module: it needs `effect` and contract
  types that `@goat2/client` does not take.
- The device stream stack stays in the shell; an L3 device feature would also take `webglFrameRenderer` and
  `hevcStreamClient`.
