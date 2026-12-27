# Office and Hangul viewer packs

## Goal

The desktop app no longer carries the Office document engine. The first time a person opens a Word, Excel or PowerPoint
file, GOAT downloads the engine and its fonts, checks them and keeps them. The same change adds Korean Hangul documents
(`.hwp`, `.hwpx`) to the viewer with rhwp. Target: the first Nightly after v0.1.0.

## Baseline & Audit Evidence

Baseline `2254122407` (2026-12-27).

- Reported (owner, Nightly 20261226.4, macOS arm64): `app.asar` 163 MB, Office wasm 51.7 MB in 5 files, CJK fonts 26.9 MB.
- Observed: the five wasm files pinned in the lock are 26.1, 10.4, 7.3, 7.4 and 0.3 MB. The pack is about 46 MB to download.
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

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_office_pack_hwp` | this lane | PR A, on-demand pack for docx, xlsx, pptx | in progress |

## Verification Proofs

- `node --test scripts/release/office-packs.test.ts`: 8 passed, 0 failed.

NOT RUN: baseline web build and packaged size (another build was running), browser tests, desktop flow, first-page timing,
Windows and Linux storage check.

## Open Gaps

1. The packs are not published, so PR A must not ship in a Nightly before PR C.
