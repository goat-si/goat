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

