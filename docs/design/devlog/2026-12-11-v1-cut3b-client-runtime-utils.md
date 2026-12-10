# V1 Cut 3B: pure client-runtime file, media, paste and text utilities into @goat2/client (2026-12-11)

Lane V1-Cut-3B, base `origin/goat2` `e7efde8e56`. Precedent: [Cut 2A](./2026-12-10-overnight-cut2a-v1-seam-reduction.md).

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


## Implementation (2026-12-11)

- Moved ZIP directory, image attachment sizing, delayed status, Markdown image, and clock utilities into client subpaths. The v1 clock re-exports the same module so server clock and deadline state remains shared.
- Split workspace file reading and queued-edit decisions into client subpaths; the v1 file-read wrapper retains the contract-specific error check and the queued-edit atom store remains in v1.
- Kept three text-paste functions in v1 beside its re-export after the orphan-export ratchet detected that the moved exports have no production consumers outside v1. The other text-paste utilities moved to the client.
- Repointed mobile imports and mocks. The remaining v1 file-preview and queued-run-edit imports require the contract-aware wrapper and atom store, respectively.
- Local implementation commits: `8199259d86`, `291418d4a1`. The locally observed `origin/goat2` advanced to `98e812109617`; the implementation remains based on `e7efde8e5697` as assigned.

## Verification

- `pnpm --filter @goat2/client test`: 127 files, 1,277 tests passed; `pnpm --filter @goat2/client typecheck`: exit 0.
- In `packages/v1/client-runtime`, `pnpm typecheck`: exit 0; `pnpm exec vp test run src/filePreview.test.ts src/queuedRunEdit.test.ts src/zip/boundedZip.test.ts src/textPaste.test.ts`: 4 files, 21 tests passed.
- In `apps/mobile`, `pnpm typecheck`: exit 0; `pnpm exec vp test run --project unit --project react` on the three changed test files: 3 files, 31 tests passed. `vp test related --run --project unit --project react` on 22 changed production files: 144 files, 1,836 passed, 1 skipped; emitted dependency sourcemap warnings.
- `python3 scripts/v1-lift.py --check`: 1,574 lifted, 231 bridges, 69 externals, 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings before this devlog update.
- The first `node scripts/check-ratchets.ts` found 301 / 300 orphan exports; the three affected functions were retained in v1. A fresh ratchet run is in progress.

NOT RUN: simulator or emulator proof, full workspace typecheck, parity and i18n gates, independent review, full CI. Mobile runtime changes require simulator evidence before a PR can land.
