# V1 Cut 3B: pure client-runtime file, media, paste and text utilities into @goat2/client (2026-12-11)

Lane V1-Cut-3B, planned on `origin/goat2` `e7efde8e56`, rebased onto `97315b2ae3` before review. Precedent: [Cut 2A](./2026-12-10-overnight-cut2a-v1-seam-reduction.md).

## Goal and limits

Move the pure (no Effect, no Node, no DOM, no `@goat/contracts` runtime value) parts of the named
`packages/v1/client-runtime/src` modules into `packages/goat2-client`, keep a re-export at each v1 path so lifted web
files and sibling lanes keep compiling unchanged, and point `apps/mobile` / `apps/desktop` imports at `@goat2/client`.
Out of bounds: `work-log/`, `apps/web/src/v1/seam/**`, `packages/v1/shared`, `packages/v1/contracts`,
`packages/v1/provider-*`, `packages/v1/source-control-*`, `scripts/ratchets.json`, Rust crates and
`packages/goat2-client/src/index.ts` (subpath exports only).

## Audit (base e7efde8e56)

`@goat2/client` may import only `@goat2/contracts-rs` and its own files (`goat2-client-impure-imports`,
`scripts/lib/ratchet-client-core.ts`), and its tsconfig has `lib: ["ESNext"]`, `types: []` (timers, `URL`,
`TextEncoder`, `Response` need a local `declare` or a structural type, as `appState/phoneHello.ts` and
`shared/fileLinks.ts` do).

| v1 module | Verdict | Why |
|---|---|---|
| `workspaceBasenameLookup`, `threadLinkPaste`, `locales` | already moved (Cut 2A) | only the phone's imports are left to repoint |
| `zip/zipDirectory` | move | plain `DataView` parsing |
| `imageAttachmentSize`, `delayedStatus` | move | no imports |
| `textPaste` | move | `KeyboardEvent` becomes a structural type, `TextEncoder` declared |
| `markdownImages` | move | its `@goat/shared` imports (path, markdownLinks, fileLinks) already live in `@goat2/client` |
| `clock` | move | only a type import of `EnvironmentId`; the key widens to `string` (branded ids still fit) |
| `filePreview` | split | all but one line is pure; v1 keeps `formatWorkspaceFileReadError` as a wrapper that adds `error instanceof ProjectReadFileError` |
| `queuedRunEdit` | split | `resolveQueuedEditExit` and `queuedRunEditBlockedReason` move; the Effect `Atom` stores stay |
| `zip/boundedZip` | stays | `jszip` |
| `projectFaviconCache` | stays | Effect `Schema`/`Base64`/`Option` and `@goat/shared/projectFavicon` (in `packages/v1/shared`) |
| `goatProjectFile` | stays | `Schema.is(ProjectReadFileError)` and contract file-name constants are the whole module |
| `promptLinks` | stays | `repositoryGroupingKeyOf` (contract runtime), `@goat/shared/model`, `AsyncResult` |
| `blockedBrowserHosts` | stays | validation is `ServerSettingsPatch` schema decoding |
| `assemblyHighlighting` | stays | `@pierre/diffs` side effect |
| `handoff` | stays | `@goat/shared/model`, `state/threadExecution`, `modelTraits` |

## Plan

1. `git mv` the movable modules (and their tests when they need nothing outside `@goat2/client`) into
   `packages/goat2-client/src/shared/`, one subpath export each; the v1 file becomes a re-export recorded with an
   `adapted:` line in `scripts/v1-lift.d/cut3b_client.txt`; regenerate `docs/v1-lift-inventory.md`.
2. Repoint `apps/mobile/src` imports of every moved module (and matching `vi.mock` paths); `apps/desktop/src` has none.
3. Verify: `pnpm --filter @goat2/client test`, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity`,
   `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`, the v1
   tests left behind and the touched mobile tests.
4. Terra (`gpt-6.1-terra`, high) review until no P0/P1; push and open a PR against `goat2` (no merge).

## Implementation

- Moved whole into `packages/goat2-client/src/shared/` behind one subpath each: `zipDirectory` (`/zip-directory`),
  `imageAttachmentSize` (`/image-attachment-size`), `delayedStatus` (`/delayed-status`) and `clock`
  (`/clock`; the server-clock key is `string`, timers are declared per file). The v1 clock is a pure re-export, so
  the phone's old and new import paths share one `serverClockSamples` / `deadlines` instance.
- Split: `filePreview` became `/workspace-file-read`; `formatWorkspaceFileReadError` takes
  `{ readFileError }` in place of `instanceof ProjectReadFileError`, and v1 keeps a wrapper that passes it, so v1
  results are unchanged. `readFilePreviewResponse` takes structural response and signal types a real `Response` and
  `AbortSignal` satisfy. `queuedRunEdit`'s `resolveQueuedEditExit` and `queuedRunEditBlockedReason` moved
  (`/queued-run-edit`); the Effect `Atom` stores stay in v1.
- `textPaste`: only `replaceTextSelection` moved (`/text-paste`). v1 re-exports `nextPastedTextFileName` from
  `@goat2/client/composer-paste`, which already declared the same function (no second copy). The large-paste
  policy (`PASTED_TEXT_ATTACHMENT_THRESHOLD_BYTES`, `pastedTextDisposition`, `wouldTextPasteExceedLimit`,
  `isPasteAsTextShortcut`) stays byte-identical in v1: it is the phone's member of the `large-paste-policy` parity
  pair in `scripts/surface-parity.json`, and moving the three functions would also leave them as orphan exports
  (`ts-orphan-exports-and-stubs` 301 / 300), since only v1 uses them. No parity waiver is needed.
- Tests moved with their modules where they need nothing outside `@goat2/client`; the `ProjectReadFileError` cases
  stay in v1 `filePreview.test.ts`. New tests: `zipDirectory`, `workspaceFileRead` (including the `readFileError`
  option), `queuedRunEdit`, `textPaste`.
- 25 `apps/mobile/src` files repointed to the subpaths (`locales`, `thread-link-paste`, `workspace-basename-lookup` from
  Cut 2A as well), including the `vi.mock` in `SettingsRouteScreen.test.tsx`. `ThreadFilesRouteScreen.tsx` keeps
  `@goat/client-runtime/file-preview` for the contract-aware wrapper, and `makeQueuedRunsAtom` / `makeQueuedRunEditStore`
  stay on `@goat/client-runtime/queued-run-edit`. `apps/desktop/src` had no imports of these modules.
- `scripts/v1-lift.d/cut3b_client.txt` pins the nine changed v1 files (`filePreview.ts`'s pin moved there from
  `v1_packages.txt`); `docs/v1-lift-inventory.md` regenerated.

## Numbers

Before the merge below: 8 modules moved or split, 726 production lines and 480 test lines (8 files) now live in `packages/goat2-client/src/shared`;
`packages/v1/client-runtime/src` lost 1,105 lines and gained 23. `goat2-client-impure-imports` stays 0 / 0 and
`ts-orphan-exports-and-stubs` stays 298 / 300.

## Verification (rebased head, before push)

- `pnpm --filter @goat2/client test`: 129 files, 1,284 tests passed. `pnpm --filter @goat2/client typecheck`: exit 0.
- `packages/v1/client-runtime`: `pnpm typecheck` exit 0; `vp test run` over `textPaste`, `filePreview`,
  `queuedRunEdit` and `zip/boundedZip` tests: 4 files, 21 passed.
- `apps/mobile`: `vp test related --run --project unit --project react` over the changed production files: 144 files,
  1,836 passed, 1 skipped.
- `pnpm -r typecheck` (8 GB heap): exit 0, every workspace project including `apps/mobile` and `apps/web`.
- `node scripts/check-ratchets.ts`: exit 0. `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 0 new.
  `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Review: Codex `gpt-6.1-terra` high, read-only, one round on `0b2be645b9`: no P0/P1/P2/P3. Before it, the lead
  replaced a first textPaste split that moved the paste threshold under a `Parity-Waiver` trailer and declared a
  second `nextPastedTextFileName` inside `@goat2/client`.

NOT RUN: GOAT Dev iPhone simulator boot and PR screenshot (this lane runs on Linux; AGENTS.md section 8 requires it for
the `apps/mobile` change before landing); Metro bundle export; full cross-platform CI.

## Merge of origin/goat2 after #5115, #5120 and #5121

`origin/goat2` `95af614366` was merged into the branch (merge commit, no rebase). #5115 added its own GOAT 2 media
classifier, `packages/goat2-client/src/mediaPath.ts` (exported from the package root), and pointed the phone's markdown
media files at it. Its rules differ from v1's `markdownImages.ts` on purpose: it allows `~/` paths and blocks control
characters and encoded separators. v1 `markdownImages.ts` stays on v1's rules for `mediaSource.ts` and
`work-log/presentation.ts`. Keeping Cut 3B's copy would have left two different `classifyMarkdownImageSource` in
`@goat2/client`, and re-exporting the new one from v1 would change v1 behavior. So the `markdownImages` move is
withdrawn: the three mobile files take `goat2`'s imports, v1 `markdownImages.ts` and its test are `goat2`'s bytes,
and its `adapted:` line and `/markdown-images` subpath are gone. Cut 3B now moves or splits 7 modules and repoints
22 mobile files. `docs/v1-lift-inventory.md` was regenerated (1,525 lifted, 244 bridges after #5121).

## CI fix after push

`Repo Hygiene` on #5118 failed in `scripts/test-v1-lift.sh` (`python3 scripts/v1-lift.py --check` itself passed): case 6
drifts `packages/v1/client-runtime/src/clock.ts` as its example of a plain lifted client-runtime file and expects
"lifted file differs from v1", but Cut 3B pins `clock.ts` with an `adapted:` line, so the script reported "adapted
file differs from recorded SHA-256". The case now drifts `modelShortName.ts`, which is still a plain lift
(`timeline.txt`). `GOAT_V1_LIFT_SOURCE=$PWD bash scripts/test-v1-lift.sh`: `test-v1-lift: ok`. `origin/goat2` had not
moved past the base (`97315b2ae3`), so no merge was needed.


## Merge of origin/goat2 at df1717c909 (2026-12-10)

`origin/goat2` `df1717c909` (53 commits past `95af614366`) was merged into the branch with a merge commit, with no
rebase or force-push. Cuts 2B, 2C, 3C, 3D and 3E had meanwhile moved `filePreview`, `imageDimensions` and
`remoteReports` into `@goat2/client` and added `./forge-definitions`. None of them added Cut 3B's subpaths, so the
conflicts kept both sides with no duplicate exports.
- `packages/goat2-client/package.json`: `goat2`'s `./forge-definitions` plus Cut 3B's 7 subpaths (`zip-directory`,
  `image-attachment-size`, `delayed-status`, `text-paste`, `clock`, `workspace-file-read`, `queued-run-edit`);
  145 exports, no duplicate keys.
- `apps/mobile/src/lib/attachmentDocument.ts`, `composerImageFit.ts`, `pastedThreadChips.ts`: each import now uses
  the `@goat2/client` subpath from whichever side moved it.
- `docs/v1-lift-inventory.md` regenerated: 1,528 lifted, 244 bridges, 69 externals, 0 problems.

The module count is unchanged: 7 modules moved or split, 22 mobile files repointed.
Verification on the merge head: `pnpm install --frozen-lockfile` with no lockfile change; `python3 scripts/v1-lift.py
--check` 0 problems; `bash scripts/test-v1-lift.sh` ok; `pnpm check:ratchets` exit 0, with no new orphaned exports;
`NODE_OPTIONS=--max-old-space-size=6144 pnpm -r --workspace-concurrency=1 typecheck` exit 0 (without the larger
heap, the plain `apps/web` `tsc` ran out of Node's default 2 GB heap on the 16 GB lane VM, with no type errors);
`@goat2/client` vitest 199 files and 1,934 tests passed; `apps/mobile` unit tests 77 files and 544 tests passed;
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings. The PR touches no `apps/web` files.

NOT RUN: GOAT Dev iPhone simulator boot and PR screenshot for this head (Linux lane, AGENTS.md section 8); full
cross-platform CI.
