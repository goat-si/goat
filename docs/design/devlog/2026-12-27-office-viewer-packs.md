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

## PR C, the plan

Built as #7551, with the publishing as two steps of the existing `publish` job, which already has the token and the lock.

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

### PR B as built

- rhwp's normal opener, not `openForViewport`: the latter refuses password files. Both draw the same page in a worker.
- `hangul.worker.ts` answers the Word viewer's calls, so pages, fit to width, text selection and pictures are shared code.
- `hangulFile.ts` checks the bytes before any download. `hangulEngine.ts` gives rhwp's WebAssembly a 1 GiB memory ceiling after the
  hash check, because the module declares none. A call that takes 30 seconds ends the worker, also when its caller gave up. At most
  1,000 pages are shown.
- `hangulPictures.ts` bounds what the memory ceiling does not cover: 64 million pixels in all, 128 pictures and 64 MB per page. SVGs
  are drawn one at a time. A page that leaves pictures out says that the preview is limited.
- Pictures rhwp cannot decode come back as bytes. SVG goes through the existing sanitiser, other formats through the bounded decoder.
- Linked pictures are never fetched, and the viewer says so. DRM, distribution HWPX and old encryption get their own message.
- Pack: `rhwp_bg.wasm`, Noto Sans KR (shared with the Office pack) and Nanum Myeongjo Regular from
  `@expo-google-fonts/nanum-myeongjo` 0.4.1, OFL-1.1, 3,056,932 bytes (the google/fonts file named above has 3,058,408).
  15.3 MB to download as the app shows it.

Reference comparison against PDFs that Hancom Office made from the same files:

| File | Source and licence | Pages here / PDF | Line ends |
|---|---|---|---|
| Press release, National Pension Fund, 2026-12-24 | Ministry of Health and Welfare, korea.kr, KOGL type 1 | 3 / 3 | 67 of 67 long lines |
| Notice on remote treatment, 2026-12-27 | Ministry of Health and Welfare, korea.kr, KOGL type 1 | 14 / 14 | 291 of 294, the rest are table cells side by side |
| Equation catalogue | rhwp's own generated file, MIT | 66 / 66 | not measured |

Pages looked at side by side: 1 of the press release, 1 and 2 of the notice, 2 of the catalogue. What does not match: letter shapes of
headings and Latin text, wider gaps around dates, slightly different letters in formulas, one middle dot drawn low like a full stop, and text up to about
3 pixels higher. Bold
headings look right and break where Hancom breaks them, so Bold stays out. This is three files. It is no claim of full
compatibility with Hancom Office. The files stay outside the repository.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_hwp_viewer` | this lane | PR B (#7550), Hangul documents | `2c7df66849` plus this commit |
| `goat2_office_pack_release` | landed | PR C (#7551), publishes the packs | `b6e921ec90` on `goat2` |
| `goat2_office_pack_hwp` | landed | PR A (#7545), on-demand pack for docx, xlsx, pptx | `1f3037478a` on `goat2` |
| `goat2_office_pack_stall` | landed | #7662, frozen first download | `da23612faa` on `goat2` |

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

### On `1271237165` (2026-12-27, macOS arm64, load below 0.7 per core)

- Web unit tests under `src/office`, `src/office-pack` and `src/components/files`: 72 passed. Office browser tests: 7 passed,
  including the exfiltration trap. Desktop `src/electron`: 16 passed. Release, stand-in and notice tests: 19 passed.
- Web and desktop typecheck: exit 0. `pnpm check:ratchets`: exit 0. `pnpm check:i18n`: 0 missing keys.
- Web build: 1,463 files and 160,869,562 bytes before, 1,455 files and 82,808,660 bytes after. No Office wasm and no CJK font is left.
- Packaged Dev app: `app.asar` 163,278,780 bytes before and 85,214,170 after, the app folder 965,445,458 and 887,380,848. The
  "before" app is the same package with the web files of the base build, not a second full build. All 1,455 web files in the
  package match the web build.
- The pack is 10 files, 44.0 MB to download and 78,312,422 bytes stored.
- Desktop app against the stand-in release, 11 of 11: renamed text file refused with no request, offline, dropped connection,
  tampered file refused, resume with a byte range, docx, xlsx and pptx open, no second download, opens after a restart with no server.
- File on another machine, 5 of 5: two scratch hosts joined over Pen through a local relay. The document exists on B only, A draws
  it, A downloads the pack and B downloads nothing.
- Hosted build served with its own `_headers`, 6 of 6: all three kinds open, the pack comes from the page's origin, no request
  leaves it, no policy violation. All 10 pack files match their hashes and are below 25 MiB.
- Notices: 288 entries before and after. The six @betteroffice entries now carry every text of their `LICENSES` folders (for
  `fonts-cjk` 11,749 to 28,077 characters). No other entry changed.
- Light and dark captures of downloading, stopped, error and the three viewers, from the desktop app.

First drawn page in the desktop app, page load to visible pixels, alternating builds, three app starts each:

| Load | Bundled, median (range) | Installed pack, median (range) |
|---|---|---|
| Word, first after app start, n=3 | 1,765 ms (1,757-1,799) | 1,771 ms (1,761-1,771) |
| Word, n=15 | 1,599 ms (1,589-1,627) | 1,609 ms (1,593-1,627) |
| Excel, n=18 | 1,397 ms (1,378-1,422) | 1,420 ms (1,388-1,537) |
| PowerPoint, n=18 | 1,396 ms (1,378-1,421) | 1,406 ms (1,381-1,433) |

How the desktop runs were made: stock Electron 45 with this branch's main process and web files and the packaged release host.
The packaged ad-hoc app stops at a macOS keychain request, and GOAT refuses a mock keychain in a packaged app.

NOT RUN: the flow inside the packaged app itself, a download from a real published pack, hosted sign-in, Windows and Linux, and
captures with `screen.tab()` (see Open Gaps 3).

### Review and re-run on `1ab0801858`

Independent review of `81ecfe969b` (gpt-6.1-terra, xhigh): no P0 or P1. Its three findings are fixed, each with a test that failed
before the fix:

1. P2: a server that accepted a request and never answered left the download running for good. It now ends after 30 seconds.
2. P2: a stored font with changed bytes was refused, but the engines drew the text without it and said nothing. The viewer now shows
   the damaged state, and Try again repairs the font.
3. P3: a second window waited without progress or Cancel. It now shows the progress of the running download and can be cancelled.

Re-run on `1ab0801858`: Office unit tests 25 passed, Office browser tests 9 passed, web typecheck exit 0, web build 1,455 files and
82,807,132 bytes, desktop flow 11 of 11, file on another machine 5 of 5, hosted build 6 of 6, light and dark captures retaken. The
packaged size and the first-page times were measured on `1271237165` and not repeated.

After release, on the first signed Nightly that carries this: open a Word, Excel and PowerPoint file in the installed app, which
covers the packaged app, the macOS keychain and the published pack together.

### PR B on `98e32dc98c`

- Office unit tests 29 passed, client and shared file type tests 86 and 97 passed, Office and Hangul browser tests 15 passed twice.
  The Hangul ones cover both formats: table, equation, bitmap and SVG pictures, password, half a file, a damaged file, renamed files,
  and no request for linked pictures, SVG references or scripts.
- The exfiltration trap was one per test run, so two files running side by side could clear each other's catches. It is now one per
  file, and the Hangul test first proves that the trap catches a request.
- Web typecheck exit 0, `pnpm check:i18n` 0 missing keys.
- Desktop flow 13 of 13. A Hangul file downloads 3 files. A Word file opened later downloads 9 more, because the Korean font is shared.
- File on another machine 5 of 5 and hosted build 8 of 8, each with a `.hwpx` file.
- Web build 1,457 files and 83,401,446 bytes. `app.asar` 85,807,496 bytes, 593,326 more than PR A: the PR A package with these web
  files, not a second full build. No rhwp WebAssembly and no Nanum Myeongjo in the app.
- Notices: 290 entries, two new. rhwp's entry carries its full third-party texts with PDFium, Nanum Myeongjo's the OFL.

NOT RUN for PR B: a real DRM or distribution file, HWP 3 files, a document of more than 1,000 pages, Windows and Linux.

### PR B review and re-run on `ece5021c2c`, after merging `goat2` at `b647ab1ddf`

Independent review of `3fba527e4e` (gpt-6.1-terra, xhigh): two P1 and four P2, all fixed.

1. P1: pictures outside the engine's memory had no common limit. They now share one budget, claimed before decoding.
2. P1: "Load anyway" had no limit. Hangul files keep 256 MB and end when nothing arrives for 30 seconds. Word, Excel and PowerPoint
   keep their older behaviour without a limit.
3. P2: pages drawn together could take each other's pictures. P2: an aborted call lost its time limit. P2: words anywhere in a file
   counted as Hangul. P2: the network test could pass without the hostile picture being handled.

Found while fixing: rhwp opens an HWPX file with a damaged body as blank pages and reports nothing. Such a file is now refused before
the download. The type check was compared with rhwp on 226 files of its test corpus and the references: all 185 that rhwp opens pass.

Results: web unit tests 258 passed before the last fix and the Office ones 39 passed after it, Office and Hangul browser tests 17
passed, file type tests 86 and 97 passed, release and notice tests 19 passed, web typecheck exit 0, discipline check 0 findings.
Desktop 11 of 11 and 13 of 13 for Hangul, other machine 5 of 5. Web build 1,461 files and 83,475,318 bytes, `app.asar` 85,882,444
bytes with these web files, other changes of `goat2` included.

Hosted: since `b647ab1ddf` a hosted page never honours `?host=`, so the earlier check without sign-in no longer works. The re-run
served the ordinary web build with the pack files and headers of the hosted build, 8 of 8. NOT RUN: the hosted build itself after the
merge, which needs a sign-in.

### PR B review, second round, on `1c9545ab49`

Same reviewer: one new P1 and leftovers of the first round. The repository allows two rounds, so the fixes below are covered by tests
and have not been reviewed again.

1. P1, fixed: the check for damaged sections trusted the size an archive declares. A 200 KB file that declared 100 bytes unpacked
   200 MB. Entries are now read in pieces and the whole check stops after 50 MB of real output.
2. P2, fixed: a server that never answers kept "Load anyway" waiting. The 30 seconds now cover the answer too.
3. P2, fixed: the word "encryption-data" anywhere in the manifest skipped the section check. Only entries listed as encrypted are
   skipped now. A package file counts as Hangul only when it uses Hancom's namespace, no longer when it mentions it.
4. Not changed: rhwp's first list of pictures is built inside its own memory, so the 1 GB ceiling covers it. A picture's key is made
   from its bytes, place, crop and size, so one key cannot mean two places. A download that trickles has no total limit, only 256 MB.
   An archive that declares the Hangul type and holds nothing else still reaches the engine, which refuses it.

Results: the four new tests fail on `1c9545ab49` and pass now. Office, Hangul and pack tests 59 passed, 17 of them in a browser.
251 real Hangul files get the same answer before and after, in at most 6 ms each. Typecheck and ratchets exit 0.

### Damaged Hangul files and stalled downloads

rhwp puts an empty section in place of one it cannot read, and reports nothing (`src/parser/mod.rs`, `parse_sections_strict`). A sound
document has at least one section, and every section has a paragraph, also when the document is empty. The viewer now checks both:

- A section without a paragraph: the pages open, with a notice that the file may be damaged and a button to save it.
- No section at all: rhwp fails when it is asked for a page. Before this, the person saw the word "unreachable". Now the same message
  and button take the place of the pages. Any other failure inside the engine gets the usual "could not be read" message.

Measured with rhwp alone in a browser: 12 real `.hwp` files, 652 damaged places. 125 were refused, 441 opened whole. All 60 that opened
without any text are caught, 38 by the first check and 22 by the second. None of the 185 sound files that open is flagged, and 13 of
those have no text. Not caught: 17 that lost more than a tenth of their text and 9 that differ slightly, because every section still
has paragraphs.

"Load anyway" now stops for every format when nothing arrives for 30 seconds. It goes on as long as data arrives.

Results on `d02d6d002a`: Office, pack and file viewer tests 162 passed, typecheck, ratchets and discipline check pass. Desktop: Hangul 13
of 13, Office 11 of 11, damaged files 7 of 7 with "Save file" giving back the original bytes. Web build 1,461 files, 83,479,559 bytes.
NOT RUN on this commit: the file on another machine and the pages served with the hosted headers.

### After v0.1.0: merge of `goat2` at `a681684f78` and the review of the two unseen commits

The merges had no conflicts. PR A needed one change: `main.ts` had 1,001 lines after the merge, one above the limit, so the pack
address is now resolved inside `ElectronProtocol.ts`.

Independent review of `d9d696c9a3` and `7bf404f20a` (gpt-6.1-terra, xhigh, new reviewer): one P1 and five P2. Fixed in `08b356bf29`,
which no reviewer has seen. Its four new tests fail without the fixes.

1. P1: the XML check kept every open element, so a small archive with millions of nested elements could fill the memory. It now stops at
   256 levels and 1,024 attributes for each element. The deepest of 91 real HWPX files has 22 levels, and none has more than 18
   attributes on an element.
2. P2: an "encryption-data" element outside its file entry, or in a broken manifest, could skip the check of a section. P2: a sound
   encrypted file with another namespace prefix was refused.
3. P2: after a WebAssembly trap the engine could be called again. Now it never is.
4. P2: a stalled download waited for the stream to confirm its cancellation.
5. Not changed, P2: sections in UTF-16 are refused. rhwp reads its XML as UTF-8 only.

Results on `08b356bf29`: web unit tests 269 passed, browser tests 71, desktop tests 16, file type tests 86 and 97, release and notice
tests 19, web and desktop typecheck, ratchets, web and hosted builds pass. Desktop flows: Hangul 13 of 13, damaged files 7 of 7, Office
11 of 11, other machine 6 of 6 with "Save file" giving back the original bytes. Pages with the hosted headers 8 of 8. Web build 1,482
files, 83,619,761 bytes. On PR A alone: 247 unit and 62 browser tests before the change in `main.ts`, which was followed by the desktop
tests, its typecheck and the ratchets. NOT RUN: a new package and its size.

CI then found that the desktop startup code was 200,337 bytes, over its budget of 200,000. The pack relay is now loaded with the first
document (199,092 bytes), and `bootBundle.test.ts` keeps it out of the startup code.

Correction: until then the desktop flows of this entry ran a main process built on 2026-12-27 at 11:05, so they did not cover later
changes under `apps/desktop`. After a new build of it on `e577630658`: Office 11 of 11, Hangul 13 of 13, damaged files 7 of 7, other
machine 6 of 6. The host is still the one built for PR A before the merge.

## Frozen first download (2026-12-28, branch `goat2_office_pack_stall`)

Reported by another lane: 3 of 48 first downloads stood still in Chromium on one machine. The server had sent everything, the worker
held its lock and did nothing for 56 s. That machine's disk later stopped answering.

Observed on `52786a273a`, macOS arm64: 260 of 260 first downloads clean (Chrome 160, headless shell 60, desktop app 40). The longest
time without a change was 4.8 s, with the server slowed to 10 MB/s. The freeze was not reproduced, so its cause is open.

With a fault put into the worker, on `52786a273a` in Chrome 157: Cancel and Download again help when a storage step never answers or
the worker is in an endless loop. When it sits in a native call, `terminate()` does not free its Web Lock, and only a restart helps.
The desktop app does the same.

Decisions:

1. A storage step may take 20 s. After that the download goes on from memory.
2. A blocked worker cannot run a timer, so the page counts the time without a sign of life and ends the worker after 45 s, or 75 s
   for a window that waits for another one. Every received chunk, storage step, unpacked chunk and written megabyte is a sign.
   Hidden windows do not count time.
3. After such an end, every try until the app starts again takes no lock and leaves the private storage alone (coordinator's rule).
4. No new texts.

Proofs on `8163e28240`: Office, pack and file unit tests 88 passed. Office and pack browser tests 12 passed, with the exfiltration trap.
Web typecheck, web build and `pnpm check:ratchets` exit 0. Desktop app with the native-call fault: message after 46 s, Try again opened
the document in 0.8 s, and after a restart the viewer was stored again. 15 of 15 normal first downloads in the desktop app clean.
Against the sources of `52786a273a`, 9 of the 21 unit tests and the blocked-worker and held-lock browser tests fail.

Review (gpt-6.1-terra, xhigh), two rounds: three P1, all fixed. The fix for the last one, `8163e28240`, has not been seen by a reviewer.

NOT RUN: a disk that really stops answering, the installed app, Windows, Linux, a real published pack.

## First signed Nightly with the packs (2026-12-29)

Observed on `goat2-v0.1.1-nightly.20261228.2` (`14b7f8f9d9a6`), macOS arm64, without starting the app:

- The release job published `office-pack-office-a3a0ce2441e4c25c` as a prerelease 3 min 35 s before the app. It has 10 files with
  46,099,404 bytes.
- The packaged app names the same 10 files. The names, which are the SHA-256 of the unpacked files, and the download sizes match the
  release file by file. None is missing or extra. The page's workers pin all 10 hashes and sizes.
- `app.asar` has 85,269,719 bytes and holds no file of the pack and no engine under another name. The relay
  (`dist/officePackProtocol-*.js`) and `officePack.worker` are in it. The WebAssembly that remains belongs to the PDF viewer, the
  terminal, code highlighting and a font helper.
- The relay of that commit ran in Node 26 against the real release. All 10 files arrived with the right size and hash. Every file was
  also resumed from its middle (206), and one after a real break at 3.0 MB. Each request went from github.com to
  release-assets.githubusercontent.com, and the range survived that redirect. 24 requests in all.
- A resume at the very end of a file gets 416. The page then loads that file again from the start, as read in `officePackStore.ts`.
- The zip matches `SHA256SUMS`. `codesign --verify --deep --strict` and `spctl --assess` accept the app, notarization ticket stapled.

NOT RUN: anything in the window of the packaged app, so the download screen, opening files, a second open and a start without a network.
GOAT's computer use refuses to control GOAT's own apps, and nobody works around that guard. **The owner's check in the installed Nightly
is open.** Also NOT RUN: Electron's own network code against the real release (Node's was used), Windows and Linux.

## PR B on `2c7df66849`, with `goat2` at `8c16219bb7` merged (2026-12-29)

`goat2` held PR A as a squash, so git saw most shared files as added twice. Each was merged against `8e2de7fd97`, the last commit of
PR A in this branch. The difference to `goat2` is the Hangul work and two backlog entries.

New: a crashed engine can no longer be marked as sound again (`trapped` in `hangul-document.ts`). A browser test in which the Hangul
pack worker blocks in every write: the page ends it, and Try again opens the `.hwp` file from memory. With the rule of #7662 switched
off, that test fails.

Observed on macOS arm64: 280 web unit tests, 22 Office, Hangul and pack browser tests and 27 desktop tests passed. Web and desktop
typecheck, web, hosted and main process build and `pnpm check:ratchets` exit 0. Desktop app: Office packs 11 of 11, Hangul 13 of 13,
damaged files 7 of 7, file on another machine 6 of 6. Hosted build 8 of 8. The desktop runs used stock Electron with this commit's
main process and web files, a stand-in release and the host built for PR A.

NOT RUN: the installed app, a download from the published packs, hosted sign-in, Windows and Linux, a new measurement of the package size.

## Open Gaps

1. The Office pack is published since `goat2-v0.1.1-nightly.20261228.2`. The Hangul pack is published by the first release that contains
   PR B. The installed app has not been checked with either of them.
2. The five @betteroffice entries of `third-party-licenses.config.json` named older versions and no longer applied. They are removed
   instead of corrected: the packages now ship their own texts, and the generator reads every file in a `LICENSES` folder.
3. In GOAT's built-in browser (host `goat2-v0.1.0-nightly.20261223.1`), the Office viewer ends with "took too long to preview". The
   base build does the same, and both builds work in Chromium at the same address. Filed in `docs/backlog/P1.md`. The page fetches the document and
   `officePreview.worker` completely, then the worker never answers. The cause is not known. Outside PR A.
4. A damaged `.hwp` file that still has paragraphs in every section opens with less text and no warning: 26 of 652 damaged places.
5. "Load anyway" for Word, Excel and PowerPoint has a stall limit and no size limit. Older than this work.
