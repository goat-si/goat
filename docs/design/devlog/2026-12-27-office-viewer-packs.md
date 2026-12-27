# Office and Hangul viewer packs

## Goal

The desktop app no longer carries the Office document engine. The first time a person opens a Word, Excel or PowerPoint
file, GOAT downloads the engine and its fonts, checks them and keeps them. The same change adds Korean Hangul documents
(`.hwp`, `.hwpx`) to the viewer with rhwp. Target: the first Nightly after v0.1.0.

## Baseline & Audit Evidence

Baseline `2254122407` (2026-12-27).

- Reported (owner, Nightly 20261226.4, macOS arm64): `app.asar` 163 MB, Office wasm 51.7 MB in 5 files, CJK fonts 26.9 MB.
- Observed in a web build of the baseline: the five shipped engine files are `docx_edit` 26,086,230, `docx_parse` 10,371,832,
  `pptx_wasm` 7,416,735, `xlsx_wasm` 7,334,411 and `ooxml_opc` 441,660 bytes, and the five CJK fonts are 26,661,554 bytes. The
  whole web build is 1,463 files and 160,869,562 bytes. About 5 MB of Latin, Arabic and Hebrew fonts stay in the app.
- The first version of the pack listed `metafile_svg_wasm`, which nothing uses, and missed `ooxml_opc`, which Word files can need.
  No test document needed it. The build guard for files outside the lock stopped the build and showed it.
- Observed: documents are drawn in two places only, the desktop renderer (from `app.asar`) and the hosted web build. No crate
  serves the web bundle.
- Observed: every engine loads its wasm through `new URL("./<name>.wasm", import.meta.url)`, so one build transform covers them.
- Observed: a release asset of goat-si/goat2-releases answers byte ranges (206) and sends no CORS header.
- Observed on Electron 45.7.0, macOS arm64, under a `goat2-dev://` page with a strict CSP: a worker appends to a file in the
  origin's private storage, finds it again after a restart, hashes it, and compiles wasm from a `blob:` URL.
- Inferred from reading code: `goat2-host-assets` has no rule of its own for docx. A `.hwp` named by a thread already downloads
  (`crates/goat2-host/tests/workspace_files.rs:504`).

## Decisions

1. Only wasm and CJK fonts leave the app. The viewer's JavaScript stays in the signed bundle and `script-src` stays `'self'`.
2. Two packs, Office and Hangul. Files are named by content, so a font both use downloads once.
3. A pack downloads whole. Fetching single fonts on demand would tell the server which scripts a document uses.
4. `apps/web/office-packs.lock.json` pins the SHA-256 of each unpacked file. The check runs after a download and on every load.
5. The client that draws the document downloads the pack. Hosts and Pen carry only the document.
6. The desktop main process relays release files, because they send no CORS header. It accepts only names in the packaged lock.
   The hosted build serves the same names from its own origin.
7. Pack releases are tagged `office-pack-<pack>-<content id>` and published as prereleases.

Conditions from the coordinator (2026-12-27), all binding:

1. A pack release never becomes the repository's latest release, and every release listing ignores it, with a test.
2. PR A stays a draft until the first pack can be published. `goat2-release.yml` is not edited and nothing is published by hand.
3. PR A proves the desktop flow against a local server that stands in for the release, with a file on another machine and the
   hosted web build.
4. First-page time with an installed pack is measured against the bundled version. Both numbers are reported.
5. PR B names the Korean serif face, its licence and its size before adding it.
6. The v0.1.0 lane has priority for heavy builds.

### Release listings and pack tags

| Listing | How it selects | Pack release |
|---|---|---|
| `fetch-prior-releases.ts:74` | prefix `goat2-v` | ignored, tested |
| `mirror-public-release.ts:207`, `:230` | prefix `goat2-v` | ignored, tested |
| `promotion-ladder.ts:158-159` | anchored `^goat2-v` patterns | ignored, pattern tested |
| `goat2-release.yml:229`, `:440`, `:2619` | anchored `^goat2-v...-nightly` pattern | ignored, pattern tested |
| `goat2-release-live.ts:141` | returns every release; `goat2-release.ts:236` and `:305` keep only tags `parseTagSpec` accepts | ignored, version step tested |
| `mldsa65-publish-guard.ts:23` | `extractChannelReleaseVersion`, prefix `goat2-v` | ignored, tested |
| `goat2-release-live.ts:169` | tags matching `goat2-*` | prefix never matches, tested |

## PR C, as text only

Not to be applied before the coordinator says `goat2-release.yml` may be edited. A job `office-packs` after `prepare`, on
`ubuntu-latest`, with the releases app token, that the publishing job `needs`:

1. Check out the release commit and run `pnpm install --frozen-lockfile`.
2. Run `node scripts/release/office-packs.ts assets "$RUNNER_TEMP/office-packs"`. It fails when the lock and the installed
   packages differ.
3. For each folder, whose name is the tag: when the release exists, download its files. When it does not, create it as a draft
   prerelease with `make_latest=false`, upload the files, then publish it with `prerelease=true` and `make_latest=false`.
4. Download every file again from its public URL, unpack it and compare its SHA-256 with the lock. Any difference fails the
   release before the app is published.
5. Check that `releases/latest` answers the same tag before and after the job.

An existing pack release is never changed or deleted: older apps and rollbacks download from it. The Windows workflow builds from
the same commit and lock, so it needs no publishing step.

## PR B notes, from reading rhwp 0.9.3 (`d29161a121`)

Inferred from its source and type file. Nothing has been rendered yet.

- `renderViewportPageToCanvas(page, OffscreenCanvas, scale)` draws a page in a dedicated worker, so no SVG or HTML of the document
  has to enter the page.
- It fetches nothing. `getExternalImageReferences()` lists linked images, and pixels appear only when the caller injects them. GOAT
  will not inject any: linked images stay blank and the viewer says so.
- Bitmaps are decoded in wasm. SVG parts (charts, WMF and EMF pictures) go through `new Image()` with a `data:` URL
  (`src/renderer/web_canvas.rs:334`), which a worker does not have. `supplyViewportImage(key, canvas)` takes them from outside, so
  the page rasterises them as it does for Office pictures (`vector-pictures.ts`). To check: how a missing one is reported.
- Passwords: `openWithPassword`. It supports HWP5 encryption version 4, compressed HWP3 and AES-256 HWPX. Older HWP3 encryption and
  DRM are not supported and need their own message.
- `measureTextWidth` must exist before the engine starts. In the worker it is an OffscreenCanvas with the pack's fonts.

### Korean serif face

Proposal, not added yet: **Nanum Myeongjo Regular**, SIL Open Font License 1.1, 3,058,408 bytes as published in google/fonts
(`ofl/nanummyeongjo`). Bold is another 3,074,720 bytes. Sizes compared from the same repository:

| Face | Licence | Size |
|---|---|---|
| Nanum Myeongjo Regular / Bold | OFL-1.1 | 3.1 MB / 3.1 MB |
| Gowun Batang Regular / Bold | OFL-1.1 | 8.4 MB / 8.2 MB |
| Noto Serif KR, variable | OFL-1.1 | 23.8 MB |
| Hahmlet, variable | OFL-1.1 | 3.6 MB |

Reason: smallest, a plain book serif close in use to Batang and Myeongjo body text, and already named in rhwp's own font notices.
To check in PR B: its licence file in the notices, its coverage of rare syllables and Hanja, and whether Bold is worth 3 MB.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_office_pack_hwp` | this lane | PR A, on-demand pack for docx, xlsx, pptx | `77bd6cac57` plus this commit, not pushed |

## Verification Proofs

On `7fb3bed933` unless noted:

- `node --test scripts/release/office-packs.test.ts`: 8 passed, 0 failed.
- `vitest --project unit src/office-pack/officePackStore.test.ts` (on the tree of `91081c7aa8`): 12 passed. Hash mismatch, resume,
  clean restart, stalled server, offline, missing release, full disk, no storage, old version, cancel.
- `vitest --project browser src/office/OfficeFilePreview.browser.test.tsx` (working tree before that commit): 5 passed, including
  the exfiltration trap (0 TCP, 0 UDP).
- `vitest --project browser src/office-pack/officePack.browser.test.tsx` (working tree before that commit): 2 passed. A stored
  engine with 4 changed bytes is refused, and Retry repairs it.
- Web unit tests under `src/i18n`, `src/office`, `src/office-pack`, `HostedSecurity` and `entryIsolation`: 195 passed, 2 failed.
  Both failures were `startLanguage.test.ts`, on the base commit too, while the Mac was overloaded. On `69647ec81e` with the load
  gone, 255 of 255 passed, so those two tests depend on load and not on this change.
- `pnpm check:i18n`: 0 missing keys, 0 problems.
- Desktop relay and protocol tests: 10 passed. Desktop `tsc`: exit 0.
- `cef0887443`: `pnpm check:ratchets` exit 0, web `tsc` exit 0.
- `node --test scripts/office-pack-stand-in.test.ts` (`77bd6cac57`): 1 passed. Relay against a local release server over HTTP.

An earlier web typecheck was reported as clean from filtered output and had in fact not been proven: plain `tsc` runs out of memory
at Node's default heap. Use `pnpm --filter @goat2/web typecheck`.

Paused 2026-12-27 10:08: the build Mac is under critical load and another lane has priority. No builds, suites or browser runs
until its pressure is ok.

NOT RUN: baseline and new web build, packaged size before and after, the build guard for engine files outside the lock, packaged
desktop flow, file on another machine, hosted build, first-page timing, light and dark captures, licence notice generation after
the version fix, unit tests after `cef0887443`, Windows and Linux storage check.

## Open Gaps

1. The packs are not published, so PR A must not ship in a Nightly before PR C.
2. The five @betteroffice entries of `third-party-licenses.config.json` named older versions (0.6.1 and 0.5.0), so they no longer
   applied to the installed 0.7.0 and 0.6.0. The versions are corrected. The generated notices still have to be compared.
