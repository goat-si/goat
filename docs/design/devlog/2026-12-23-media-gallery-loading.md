# 2026-12-23 Media Studio gallery, lightbox and loading (lane G, PR4)

Stack: PR4 of the Media Studio options stack, branch `goat2_media_opts_4_gallery`, built from `goat2` at
`0d6a765007` and taking PR3 (`goat2_media_opts_3_ui`) in by merge when it is pushed (no rebase, AGENTS.md).

## Problem

On the hosted web the gallery cost far more traffic than it showed:

- `useMediaFileSrc` fetched every mounted tile into a blob at mount, so `loading="lazy"` saved nothing.
- Video tiles loaded `item.url`, the whole file; over 64 MiB it returned nothing.
- The hosted blob cache was keyed by the capability URL, and the host mints new random tokens on every listing
  (`crates/goat2-host-media-gen/src/file_tokens.rs` `mint`/`decorate`). The store relists after every finished
  generation (`packages/goat2-client/src/mediaStudioStore.ts` `loadFirst`), so every visible thumbnail downloaded again.
- Downloads on the hosted web went through the JSON Pen fetcher, capped at 8 MiB
  (`packages/pen-protocol/src/client/http1.ts:16`); only the asset fetcher allows 64 MiB (`apps/web/src/hosted/hostedPenTransport.ts:406`).
- The lightbox showed the original at its natural size with nothing in between, and the details lacked file size, format
  and what was requested.

## Measured (60-item page: 45 images, 15 videos, one video of 80 MiB)

`apps/web/src/slot-features/media-studio/MediaGallery.hostedLoad.test.tsx` renders the page over a counting hosted fetch
(stub IntersectionObserver reports 12 tiles near the view at first paint). The same file ran on `0d6a765007` for the
baseline.

| Moment | Before (0d6a765007) | After |
|---|---|---|
| First paint | 60 requests, 90,292,224 bytes | 9 requests, 442,368 bytes |
| Relist (every link re-minted) | +60 requests, +90,292,224 bytes | 0 requests, 0 bytes |
| Whole page scrolled into view | 120 requests, 180,584,448 bytes in total | 45 requests, 2,211,840 bytes |

In Chromium (`apps/web/src/MediaGalleryLoading.browser.test.tsx`, real `.ms-canvas` scroller, 1440x900) requests stay
below the 45 thumbnails at first paint, grow only after scrolling, are thumbnails only and never repeat.

## What changed

- `apps/web/src/hosted/hostedHttp.ts`: `loadHostedAssetBlob(url, { cacheKey, signal, priority })` returns a typed result
  (ok, offline, failed with reason, cancelled). In-flight loads count their callers; a load is skipped only when every
  caller aborted before it took one of the four slots. `priority: "high"` goes to the front of the queue. Pins
  (`retainHostedAssetBlob`) keep a shown blob out of eviction. A 384 MiB byte budget applies to keyed entries only, so chat
  assets and avatars keep the old 768-entry behaviour. `fetchHostedAssetBlobUrl` keeps its signature. MIME allowlist,
  64 MiB cap and the clear on host change and sign-out are unchanged.
- `apps/web/src/media-gen/useMediaFileSrcCache.ts` (new): per-file state keyed `media:<id>:<variant>:<sha256>`, read through
  `useSyncExternalStore`. A clear resets entries; wanted ones load again only once the new session reports ready.
  A failed file loads again when a relist brings a new link. `downloadMediaItemFile` downloads hosted files through the
  64 MiB path and reuses a cached original.
- `apps/web/src/media-gen/useMediaFileSrcViewport.ts` (new): one IntersectionObserver per scroll root (`.ms-canvas`),
  600px ahead. `apps/web/src/media-gen/useMediaFileSrc.ts`: `useMediaItemFile` (no new React effects; ref callbacks start
  and cancel loads); `useMediaFileSrc` keeps its signature for lane U's caller.
- Gallery tiles load their thumbnail only near the view. Video tiles are still cards (play mark, duration, and the size
  when over the hosted limit) and never read the file, on desktop too: desktop loses its first-frame preview until the
  host makes posters. Failed tiles say so with Retry; offline tiles say they load when the connection is back.
- Lightbox: a box with the recorded shape, as large as the stage allows and never past the real pixels. The cached
  preview fills it at once; the original loads (no neighbour prefetch) and replaces it after it decoded, in the same box.
  Videos load on open and show the still card with size while loading. Over the hosted limit the stage says the size and
  that it opens on the computer where the file is stored (a desktop app on another machine cannot play it either: the
  peer proxy rejects videos); the inspector's primary action becomes Copy file location.
- Inspector: Model, Ratio, Pixels, Resolution, Quality, Format, Background, File size, Length, Created. When the item
  recorded its request (a resolution), a clear difference shows as "3:2 · requested 16:9"; models with approximate
  sizes (`outputSizesApproximate`) only get the shape note. The PR1 fields are read through an optional local type
  until PR3 is merged in.
- Chat panel: the preview first, the original in the lightbox; a video stays a still card until Play.
- CSS: still card tokens, tile states, the lightbox frame and swap, a narrow-screen cap on the details sheet,
  `(hover: none)` rules so a sticky touch hover does not flash the veil (touch reaches every action through the lightbox),
  and both reduced-motion blocks. 19 new `mediaGen` keys in all nine languages.

## Follow-ups for host and hub work (not in this PR)

- Video posters: the host mints a thumbnail only for images (`crates/goat2-host-media-gen/src/file_tokens.rs:81`), so
  video tiles cannot show a frame without reading the video.
- A middle preview size: thumbnails are 640px (`crates/goat2-host-media-gen/src/library.rs:461`); a 1280-1600px variant
  would let the lightbox show a sharp image sooner than the original.
- Range requests over Pen: the hosted asset path buffers the whole body (`apps/web/src/hosted/hostedHttp.ts:354`, cap at
  `apps/web/src/hosted/hostedPenTransport.ts:406`), so hosted video cannot stream and files over 64 MiB cannot be
  opened or downloaded on the web at all.
- The peer proxy accepts image types only, so a remote video of any size returns not found
  (`crates/goat2-host-ws/src/media_gen_library_http.rs:430`).
- `downloadMediaItem` (`apps/web/src/media-gen/api.ts:265`) still uses the 8 MiB JSON path on the hosted web; Media Studio
  now calls `downloadMediaItemFile` instead, and nothing else calls it.
- A fetch whose transport promise never settles after a dropped connection keeps its slot (unchanged from before).

## Verification

See the PR description for the exact commands and results on the final head.

## Comparison ledger rows (lane C round 1), added the same day

PR2 (`goat2_media_opts_2_client`) is merged into this branch, so the inspector reads PR1's item fields and PR2's
`mediaStudioExpectedOutput` instead of its own size table, and failed cards use `classifyMediaGenerationError`.

- Row 9 (P1): the gallery measures the floating prompt dock (`.ms-dock`, lane U's, not restyled) and adds only the bottom
  room the canvas padding lacks; tiles carry `scroll-margin-bottom` equal to the dock clearance, so focus back from the
  lightbox and a newly created tile stop above the dock. Chromium at 390x844: the lowest tile ended at 667 px under a
  dock starting at 576 px with the extra room switched off (test fails), and clears it with the change (test passes).
- Row 10: Copy prompt moved next to the prompt; Resolution, Quality, Format and Background rows show only when recorded.
- Row 11: the five icon tools keep the app tooltip (focus and hover) with text equal to their accessible name.
- Row 12: running cards show one quiet line (model, shape, resolution, quality); two or more running jobs show a count
  above the grid (the canvas bar is lane U's, so the count sits at the top of the gallery).
- Row 13: the failed card says the classified cause in one sentence first and keeps the provider's text, passed through
  `redactDiagnosticText`, behind Details; Retry stays on one line. Two keys were added for kinds without copy yet:
  `mediaGen.error.missingKey` and `mediaGen.error.upstream` (posted on the stack board for lane U).
- Row 15: items recorded with `transparentBackground` sit on a token checkerboard in the tile and the lightbox.
- Left for later as the ledger says: row 14 (search, date groups), row 16 (host video posters, see follow-ups), row 22.

## Verification (observed 2026-12-23, branch head a95f77caf9, Chrome via GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH)

- `pnpm --filter @goat2/web typecheck`: exit 0.
- `vitest --project unit --project unit-compiled` on src/media-gen, src/slot-features/media-studio, src/hosted, src/assets,
  src/bot-home/botAvatarApi.test.tsx, src/timeline: 694 passed.
- `vitest --project browser` on MediaGalleryLoading, MediaStudio, MediaStudioSilhouette, MediaStudioProviders: 18 passed.
- `pnpm check:i18n`: 0 missing keys, 0 problems.
- `pnpm check:ratchets`: fails only on ts-orphan-exports-and-stubs (223 / 219), all seven new entries from PR2's
  `packages/goat2-client/src/mediaStudioDraftOptions.ts` exports that PR3 wires; expected to clear after PR3 is merged in.
  At fd3a1f65bc (before the PR2 merge) every ratchet passed.
- Screenshots: before (0d6a765007) and after, light and dark, 1440x900 and 390x844, kept on the lane machine and
  attached to the PR description.
- NOT RUN: the packaged desktop app and a live host (web harness with fixture hosts only; no real generations).
- NOT RUN: full CI (not allowed for this lane); the fast lane runs once on the final head.

## Final review P1: an evicted blob left a dead view (fixed 2026-12-23, on top of 2b6d3d7247)

- Cause: `requestMediaFile` (`apps/web/src/media-gen/useMediaFileSrcCache.ts`) reused any ready entry. `evictOverBudget`
  in `apps/web/src/hosted/hostedHttp.ts` revokes unpinned keyed blobs past 384 MiB or 768 entries without telling the
  cache, so reopening an original or a video after more than 384 MiB of others showed a revoked URL: a broken video with
  no Retry, an original stuck on "Loading original", and the same in the chat panel video.
- Fix: `hostedHttp.ts` names each key it evicts to `onEvictHostedAssetBlob` listeners (after revoking; never on a clear,
  never a pinned key). The file cache resets that entry to idle and loads it again when it is still wanted, and
  `requestMediaFile` also restarts a ready entry whose URL `peekHostedAssetBlob` no longer returns.
- Views: `useMediaItemFile` gains `onElementError(src)`. When the `<img>` or `<video>` fails on the current URL, that URL
  reads as failed (`reason: "broken"`) with Retry, so the lightbox original and video, the panel image and the panel
  video never stay dead. Retry fetches again when the blob is gone.
- Tests: `useMediaFileSrcCache.test.ts` (request, evict with 7 x 60 MiB, request again: a new working URL; a subscriber
  sees idle at once; a wanted file reloads), `MediaLightbox.test.tsx` (reopen after eviction, video and original error
  with Retry, panel video error with Retry), and an eviction listener case in `hostedHttp.test.ts`. With the cache, hook
  and view files at 2b6d3d7247, the six cache and lightbox cases fail and they pass with the fix (the panel case was
  added after that run).
- Removed a leftover `console.log` from `apps/web/src/MediaGalleryLoading.browser.test.tsx`.
- Verification on this tree under a check receipt: typecheck exit 0; unit 716 passed; browser 19 passed;
  `pnpm check:ratchets` exit 0 (64 PASS, 0 FAIL); `pnpm check:i18n` 0 problems. Screens in their normal states did
  not change, so the uploaded screenshots stand.
- NOT RUN: fast CI on this head (held until lane U's last fixes land; one run on the last head).

## Comparison round 2 (lane C ledger on 2b6d3d7247), PR4 rows

- Row 15: the lightbox checkerboard was there but drawn with the light theme's black-alpha squares on the always-dark
  stage, so it could not be seen. The lightbox frame now uses its own light-on-dark checker tokens
  (`--media-lightbox-checker-a/b` in `apps/web/src/media-gen/media-studio.css`); the Chromium test checks the computed
  background and takes a `transparent-*` shot at both sizes and themes.
- N7: a recorded pixel size ("1536x1024", OpenAI) no longer repeats as a Resolution row. It folds into Pixels, which
  names the request only when the result clearly differs; tiers ("2K") keep their row. Pixel strings show as "W × H",
  also on the running card (`apps/web/src/media-gen/mediaLabels.ts`).
- N8: the running card's option line wraps to two lines instead of cutting off the quality.
- N2: at 600 px or narrower, or with a coarse pointer, tile, lightbox and inspector buttons are at least 44 px each way;
  the Chromium test measures them at 390 px.
- N9 (PR4 part): media lengths and elapsed times read through the locale (`mediaGen.studio.seconds`, shared with PR3: "4초", "4s",
  "4 s"); a minute or more stays m:ss. The too-large sentence ends in 해요체. The error sentences, 제공자, 모양 and the
  picker strings are PR3's (lane U).

## Bundle budgets after merging PR3 8e20eac2c2 (2026-12-23)

`node apps/web/scripts/check-entry-bundle.mjs` after merging PR3 failed on two budgets: the `goat.media-studio` chunk
(25,307 / 23,000 B gzip) and the "threads with a terminal drawer" first frame (2,960,546 / 2,960,000 B gzip). PR3 alone
measured 22,533 B and 2,959,338 B. The limits stay as they are; code that is not needed when the page opens moved out:

- `apps/web/src/hosted/hostedBlobCache.ts` (new): the blob cache (fetch queue, MIME allowlist, 64 MiB cap, LRU, keyed byte
  budget, pins, eviction listeners) left `hostedHttp.ts`, which is in the web entry. `hostedHttp.ts` keeps the source,
  the clear and ready signals, `HOSTED_ASSET_MAX_BYTES` and the async `fetchHostedAssetBlobUrl`, which loads the cache
  module on first use and returns nothing if a clear happened while it loaded. `setHostedHttpSource` starts loading the
  module when the hosted web registers its transport, so the first avatar or chat image does not wait for it; the
  desktop and the local web never load it. Chat assets, avatars, the MIME allowlist, the 64 MiB cap and the clear on host
  change and sign-out behave as before (`hostedHttp.test.ts`, `botAvatarApi.test.tsx`, `HostedSettingsParity.test.tsx`).
- The lightbox and its details panel load on the first pointer or focus on the stage (or an open) instead of with the
  studio (`MediaStudioMode.tsx`); a failed chunk load closes the open and shows the app's chunk-load toast, as the mask
  painter does.
- Running and failed job cards moved to `apps/web/src/slot-features/media-studio/MediaPendingTile.tsx`, preloaded on the
  same stage pointer or focus (typing a prompt) and whenever a job is listed; until it is here a job shows a same-shape
  placeholder. The failed card's redaction rules (`@goat2/secret-redaction`) load only when Details opens, and nothing
  shows unredacted meanwhile.

| Budget (gzip) | PR3 8e20eac2c2 | PR4 before the split | PR4 now | Limit |
|---|---|---|---|---|
| `goat.media-studio` chunk | 22,533 | 25,307 | 22,928 | 23,000 |
| Web entry | 1,396,092 | 1,397,281 | 1,395,791 | 1,428,000 |
| First frame, threads with a terminal drawer | 2,959,338 | 2,960,546 | 2,959,116 | 2,960,000 |

The studio chunk has 72 B left under its limit.
## Merge with goat2 after #7054, #7063 and #7249 (2026-12-24)

Merged the updated PR3 branch, which contains `goat2` ad85f5ca06, into 225661425b (a merge, no rebase). Text conflicts:
`hosted/hostedHttp.ts`, `media-gen/media-studio.css` and `slot-features/media-studio/MediaGallery.tsx`.

- Hosted blobs: #7254 added `/api/appearance/themes/` to the allowed paths in `hostedHttp.ts`, in the block this PR had moved to
  `hostedBlobCache.ts`. The prefix moved with it. Without it a hosted window drops the theme's background image:
  `hostedAssetPath.test.ts` failed until the prefix was there. That test now imports from `hostedBlobCache.ts`.
- The gallery and the state notices use #7249's `EmptyState`. Before / After uses the shared segmented control. The 44 px
  touch rule follows it, and the Chromium test now measures it at 390 px.
- The lightbox frame, the status label and the focus rings of this PR use the corner and focus tokens. The status label is
  no longer a capsule (DESIGN.md 2.3).
- `check-discipline` reported 11 fixed waits in this PR's tests. The screenshot waits now wait for pictures and animations.
  The two quiet windows that prove no further request follows, and the 0 ms flushes, carry a reason.
- Bundle after the merge (gzip, limits unchanged): `goat.media-studio` 22,461 of 23,000 B, the web entry 1,379,592 of
  1,428,000 B, the first frame of threads with a terminal drawer 2,934,814 of 2,960,000 B. The 72 B above was before it.
