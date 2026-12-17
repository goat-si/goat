# Desktop app diet: unused bundled Node and the app.asar audit

## Goal

Shrink the GOAT 2 desktop app (owner priority 2026-12-17: Nightly `.app` about 1.0 GB, with `app.asar` 155 MB and the
bundled `node` 140 MB) without breaking any runtime caller or weakening the Electron fuses. The native host binaries
(`goat2-host`, the computer use helper) belong to a separate lane and are out of scope here.

## Baseline & Audit Evidence

Baseline `origin/goat2` `c4cd423907fc5979bfb01af3fe264875222c1eaf`.

**Bundled Node (observed by reading code at the baseline).** The desktop app staged the pinned server Node
(`scripts/release/fetch-server-runtime.ts`, only `bin/node` and `LICENSE`) at `Contents/Resources/node/bin/node`
(`scripts/build-dev-app.sh`, used by `.github/workflows/goat2-release.yml` for the macOS app) and at
`resources/node` for the Linux and Windows desktop (`scripts/release/package-platform-release.ts`). It was added for
Node helpers under the RunAsNode fuse (#5113). Every helper has since been retired: browser helper (#5166), forge
helper (#5188), engine helper (#5211); the speech helper runs as `goat2-host --speech-worker`.
`scripts/verify-electron-fuses.ts` `BUNDLED_NODE_HELPERS` is `[]`, and
`goat2_engine_api::process::bundled_node` (`crates/goat2-engine-api/src/process.rs`) has no caller outside its own
tests. Other Node lookups start a Node from PATH or a known install folder, never the app's copy: ACP sign-in browser
helper (`crates/goat2-host-engines/src/engine/acp/mod.rs`), control workflows
(`crates/goat2-host-mcp-dispatch/src/mcp/control_extended/workflow.rs`), device toolchain
(`crates/goat2-host-device/src/device/toolchain.rs`), Windows npm shims (`crates/goat2-engine-api/src/windows_shim.rs`).
`apps/desktop/src` never names the folder. The fuse verifier already treats the Node as optional
(`verifySignedAppEntitlements` checks it only when present; `verifyHelperRuntimes` passes with no helpers). The
server archives (`package-mac-release.ts` and `package-platform-release.ts` server stages, both installers, the host
updater's `required_entries`) keep their Node and are unchanged.

**app.asar (observed: `apps/web` and `apps/desktop` built at the baseline and measured).** The archive is
`apps/web/dist` plus `apps/desktop/dist` (1.6 MB) plus a generated `package.json`, `build-info.json` and an icon
(`scripts/build-dev-app.sh` app stage). `pack-app-asar.ts` already
drops sourcemaps, test files and OS metadata, and the build emits no `.map`. A reference walk from the HTML entry
points over every filename mentioned in a JS, CSS, HTML or JSON asset reaches all but three files: `third-party-licenses.json`
(0.8 MB, must ship), `_headers` (3 KB, a static-host file) and one 3 KB JSON. By type (MB = 10^6 bytes): JS 55.2,
WASM 54.4 (office engines: `docx_edit` 23.2, `docx_parse` 9.8, `pptx` 6.9, `xlsx` 6.7 and `xlsx_lean` 5.8; both
`xlsx` builds are referenced by the spreadsheet worker, but `apps/web/src/office/spreadsheet.worker.ts` calls
`initWasm()` with defaults, which selects the full build, so the lean one ships without being loaded on the current
path), zstd office fonts 31.4 (Noto CJK 26.7 of it), device frame models 12.1, other fonts
and PDF.js data about 6. About 6 MB of the JS is a second copy of the Shiki grammars: one `shiki@4.6.0` is installed,
but the `@pierre/diffs` diff worker is bundled apart from the main graph (`langs-*.js` reached from the worker's
`shiki-*.js` and from the main `resolveLanguages-*.js`). Electron's 55 `.lproj` locale folders total 8.7 MB.

## Decisions

- Stop staging Node in the desktop app on every platform (this lane). The Linux launcher drops its `ldd` probe of that
  Node. The signing script's Node entitlement branch and the fuse verifier stay as they are, so a future helper can
  bring a Node back under the same checks.
- No packaging cut in `app.asar`: everything large in it is referenced by the web build, and removing a referenced
  asset from the archive would break the import that names it. The real savings there are web-side (follow-ups
  below). Dropping `_headers` saves 3 KB and was not worth a change.
- Electron locales stay: removing a locale changes `navigator.language` and default date and number formats for users
  whose system language has no pack, for about 7 MB.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/388f50c2` | desktop-diet lane | desktop Node removal + release fixtures | `3820c4592d` code head (2026-12-17) |

## Verification Proofs

- Real macOS app builds with `scripts/build-dev-app.sh --build-sha <sha> --out-tag <tag> --ad-hoc` (Dev channel) of
  the baseline and of `3820c4592d`, measured file by file (bytes, then MiB):

  | Part | Before | After |
  |---|---|---|
  | whole `.app` | 1,138,895,910 (1,086.1 MiB) | 992,250,038 (946.3 MiB) |
  | `Resources/node` | 146,645,410 (139.9 MiB) | 0 |
  | `Resources/app.asar` | 163,313,292 (155.7 MiB) | 163,313,292 (155.7 MiB) |
  | `Resources/bin` (host lane) | 437,914,587 | 437,914,587 |
  | Electron Framework | 261,038,887 | 261,038,887 |
  | `Helpers` (host lane) | 126,433,994 | 126,433,994 |

  Saved 146,645,872 bytes (139.9 MiB, 12.9%): the Node plus 462 bytes of seal metadata.
- After app: the build's own verifier and `node scripts/verify-electron-fuses.ts --app <app>` exit 0 (fuses 7/7,
  ASAR integrity, entitlements 0/6 disable-library-validation, "Node Helper Runtimes: PASS (helpers: none; shipped Node:
  no)"); `codesign --verify --deep --strict` OK; the build's Stage 2 compile-cache run loaded every lazy chunk from the
  asar; the speech worker check loaded the signed engine.
- Launch smoke of both apps against a scratch data home and an unused port: `/health` ok after 12 s (before) and 11 s
  (after), `boot: first app window painted` and `host ready` in both, 0 host ERROR lines and the same 9 provider probe
  warnings (minimal PATH) in both, no log mentions of a Node runtime; both runs stopped their processes.
- `node --test scripts/release/package-windows-stage.test.ts` fails on the baseline packager ("the desktop app ships no
  Node runtime") and passes after.
- `pnpm --filter @goat2/desktop typecheck` exit 0; `pnpm --filter @goat2/desktop test` 1993 pass 0 fail;
  `node --test scripts/verify-electron-fuses.test.ts` 24 pass; `node scripts/verify-electron-fuses.ts` exit 0
  (file unchanged against the baseline); release tests (package-windows-stage, linux-desktop-wrapper,
  package-mac-release, verify-release-artifacts, desktop-fuses, standalone-node-policy, verify-mac-compile-cache,
  verify-desktop-pen, fetch-server-runtime, windows-nsis-update, standalone-node-security) 96 pass, 0 fail, 2 Linux-only
  skips; `pnpm lint:oxlint` exit 0; `pnpm check:ratchets` exit 0; `scripts/check-discipline.ts` 0 findings;
  `git diff --check` clean.
- The new Linux launcher, generated from the packager, run on Linux x86_64 with stubs: a missing library exits 127 and
  names it; a healthy run execs the app with its arguments.
- Independent review of `efd3ef6c8e` (codex gpt-6.3-astra, high): 0 P0 / 0 P1 / 0 P2 / 1 P3; the P3 (verifier fixtures
  still seeded a desktop Node) is fixed in `3820c4592d`.

NOT RUN: Nightly and Stable channel builds with Developer ID signing and notarization; Linux and Windows desktop
release packaging on their CI runners and a Windows install or update run; a full in-place update from an older app.

## Open Gaps

1. Web-side `app.asar` savings, for the `apps/web` owners: lazy-fetch or system-font fallback for the 26.7 MB of
   Noto CJK office fonts; share one Shiki grammar set between the main graph and the diff worker (about 6 MB); review
   whether the `xlsx` lean WASM build (5.8 MB, not selected on the current path) needs to ship.
2. Linux in-place updates keep the previous app, including its Node, in a `.previous-*` folder beside the install
   (`apps/desktop/src/updates/prepareInPlaceUpdate.ts`); leftover cleanup skips those folders
   (`apps/desktop/src/updates/updateLeftovers.ts`). That is by design and unchanged here.
