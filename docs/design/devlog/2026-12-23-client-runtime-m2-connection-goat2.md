# client-runtime M2: connection, relay, rpc, platform, authorization and goat2 into @goat2/client

## Goal

Move the production files of `packages/client-runtime/src/{goat2,connection,relay,rpc,platform,authorization}` that web,
desktop or another package reaches into `@goat2/client`, point those importers at `@goat2/client/...`, and lower
`client-runtime-nonshim-prod-files`. Files only the React Native app reaches stay untouched until that app is removed.
Nothing under `apps/mobile` changes.

## Baseline & Audit Evidence

- Base `aac231cf0d` (2026-12-23). Class C3: package boundaries and exports, no wire contract or behavior change.
- Observed (`scripts/lib/ratchet-lattice.ts`): 353 files counted, 116 of them in the six directories.
- Observed (import graph over `apps`, `packages` and `scripts`: relative paths, package subpaths, `import()` and
  `vi.mock` followed transitively; the `apps/web` TypeScript program lists the same files):

  | Reached by | Files | Action |
  |---|---|---|
  | web and the React Native app | 3 (`connection/environmentLoopbackUrl`, `connection/desktopLocal`, `goat2/shellLive`) | move, leave a forwarder |
  | web or packages only | 0 | |
  | the React Native app only | 104 | leave |
  | React Native tests only | 1 (`connection/supervisorTestSupport`) | leave |
  | only files and tests inside client-runtime | 8 (`connection/layer` and 7 test helpers) | leave |

  `apps/desktop` resolves no client-runtime file.
- Open pull requests 7075, 7082 and 7067 touch none of the files this slice changes in `apps/web`.

## Decisions

- `connection/desktopLocal` and `connection/environmentLoopbackUrl` go to Zone B (`runtime/connection/`). The
  `@goat2/shared/hostClassification` import becomes `@goat2/client/host-classification`, which it already forwards to.
  No `@goat2/shared` module moves here (the sibling lanes own those).
- `goat2/shellLive` mixes three things, and Zone B allows neither timers nor the bare `@goat2/client` barrel, so it
  splits by what each part needs. The zone allowlists do not change.
  - `SessionHostClient` (the only part web uses) goes to Zone A, `src/hostClient/session.ts`,
    `@goat2/client/session-host-client`.
  - The persist throttle goes to Zone A, `src/shellPersistThrottle.ts`, `@goat2/client/shell-persist-throttle`. It
    declares the two timers it calls, as `src/shared/clock.ts` does.
  - The project equality and remote machine helpers go to Zone B, `runtime/goat2/shellLive.ts`, which re-exports the
    throttle by name so the old path keeps every name its callers import.
- The `@goat2/client-runtime/goat2/shell-live` package export goes: web was its only importer.
- `desktopLocalConnectionId` is deleted: nothing in the repository called or tested it, and as a budgeted file its new
  home would have added an orphan export.
- `@goat2/client/card-sync` is a new subpath, because `runtime/goat2/shellLive.ts` needs `makeLauncherOwnerIndex` and
  Zone B may not import the barrel.
- The throttle test splits: the shell interval and flush cases move beside the throttle, the thread interval case stays
  in client-runtime with `threadMethod`.
- Only the ceilings this move brought down are lowered. `check-ratchets --lower` offered others that upstream work had
  already improved; they stay for their own lanes.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/migrate-client-runtime-m2-conn` | M2 lane | this slice | code head `755c6b2ed6` (2026-12-23) |

## Verification Proofs

On `755c6b2ed6` unless noted, Linux lane machine, base `aac231cf0d`:

- Ratchets: `client-runtime-nonshim-prod-files` 353 -> 350, `deep-relative-package` 13 -> 12,
  `v1-seam-pkg-v1-imports` 96 -> 95. `goat2-client-impure-imports` and `goat2-client-runtime-zone-impure-imports` stay 0.
  `ts-orphan-exports-and-stubs` is 216 before and after. `node scripts/check-ratchets.ts` exit 0.
- `node apps/web/scripts/check-entry-bundle.mjs`: passes, and every size equals the base (entry 4,689,609 B raw,
  1,395,785 B gzip; the five first frames are equal too).
- `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `node scripts/check-frontend.ts --changed
  origin/goat2` ok; `node scripts/check-surface-parity.ts` 0 findings; `pnpm lint:oxlint` and `check:i18n` exit 0.
- `pnpm -r typecheck` exit 0 (on the code of `f4a6b6e78c`; the next commit changes only `scripts/ratchets.json`).
- `@goat2/client` 291 files / 2767 tests pass.
- `@goat2/client-runtime` (Node 26.12.1): 427 of 428 files, 5175 of 5176 tests. The one failure,
  `goat2/threadMethod.memoryWarning.test.ts`, hit its 5 s timeout at load 9 on 4 cores. Run alone it passes 3 of 3 on
  the head and 3 of 3 on the base.
- Web unit, the folders around the moved client plus entry isolation, core parity and ratchets: 211 files / 1260 tests.
- Mobile `hermesRuntimeSafety`, `startupModuleGraph` and `platformExportsCoverage`: 155 tests pass with a 6 GB heap. With
  the default 2 GB heap the `hermesRuntimeSafety` worker ran out of memory; the base was not tried that way.
- Text comparison of old and new files: only imports, comments, the timer handle type and the deleted helper differ.
- Independent review (codex `anthropic/claude-opus-5-6`, high) on `755c6b2ed6`: PASS, no P0, P1 or P2. Its two P3s were
  gaps in this entry, fixed here.

NOT RUN: the full web unit suite and the web browser suite locally (`ci:web` runs them on the PR head).
NOT RUN: the full mobile suite, a Metro bundle and a simulator or emulator boot (no `apps/mobile` file changed).
NOT RUN: `cargo` (no Rust change).

## Merge of origin/goat2 (2026-12-23)

Merged `origin/goat2` `9865f11231` (#7092) as `3af3e7ef3e`. Two conflicts:

- `apps/web/src/browser/openEnvironmentUrl.ts` keeps the `@goat2/client/runtime/connection/environmentLoopbackUrl` import.
  #7092 had added a `./connection/environment-loopback-url` export to client-runtime for this one import; nothing uses it
  now, so it is removed.
- `scripts/ratchets.json` keeps #7092's ceilings, less this slice's drops measured on the merge:
  `client-runtime-nonshim-prod-files` 337 -> 334 and `v1-seam-pkg-v1-imports` 87 -> 86. `deep-relative-package` stays 9,
  because #7092 had already removed the same relative import. These replace the ratchet numbers above.

On `3af3e7ef3e`: `pnpm -r typecheck` (run on the same code just before the merge commit), `check:frontend`, oxlint and
`check-discipline` (0 findings) pass. `check:entry-bundle` passes with the entry and all five first frames the same size as
`9865f11231`. `@goat2/client` 2767 tests; client-runtime connection, relay, forwarder, shell and thread method tests 938;
web host, browser, entry isolation, core parity and ratchet tests 961.

NOT RUN: the rest of the client-runtime and web unit suites again after the merge.

## Open Gaps

- 113 counted files stay in the six directories: 104 only the React Native app reaches, 1 only its tests reach, 8 only
  client-runtime itself reaches. The deletion of the app should take all of them.
- `apps/web/src/perf/coordinatorStream.performance.browser.test.tsx` reads
  `packages/client-runtime/src/goat2/testing/longThreadFixture.ts` by relative path. The ratchet does not count test
  fixtures, so it stays here; it needs a new home before client-runtime's `goat2/` folder is deleted.
