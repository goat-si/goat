# P14-2: immutable HTTP cache for content-addressed blobs + Worked-for hover prefetch

## Goal

One Ready PR against `goat2` (merge left to the coordinator) that makes two repeat costs disappear:

1. A thread blob, attachment or icon the browser already has costs nothing on a reload or in another window:
   `/api/assets/{token}/{name}` answers `Cache-Control: private, max-age=31536000, immutable` for sources whose bytes
   never change under a URL, and a second mint hands out the same URL. Files that can change in place keep
   `private, max-age=3600` and revalidate. Locked by `tests/route_wire_classification.rs` and wire row #29.
2. Opening a folded "Worked for" turn in the web timeline is instant: resting the pointer (or keyboard focus) on the
   header for 120 ms loads the turn's work first, never on Save-Data, cellular or 3G-and-slower links, deduped, with no
   timer left behind.

The 65-route wire classification, `http_wire` zstd and weak `ETag`/304 (P14-1) were already landed and are reused.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `41e5670357f` (2026-12-12). The Part 14 PRD is not in this repository (as recorded by
P14-1); the scope comes from the lane brief (reported by the origin thread). Classification: C3 (two crates and the web
app) with a security-sensitive part (cache policy of private user files).

A (pre-build audit), inferred from reading code at the baseline:

- Asset URLs are not content hashes: a token is 32 random bytes naming an in-memory claim for one hour
  (`crates/goat2-host-assets/src/assets/serve.rs` `mint_opened`). Whether a URL may be immutable therefore depends on
  whether the claim's bytes can change while the token lives.
- `ThreadBlob`: `assets.json` pins one SHA-256 per attachment id; other bytes under that id are `Conflict`
  (`service.rs` `put_thread_blob_gated`, `put_tool_output_image_blob_gated`, `adopt_thread_blob_gated`);
  `write_new_blob` creates files new and never replaces one (`storage.rs`). Upload attachment ids are fresh
  (`uploads/create.rs` `new_id("att")`), a second PUT with other bytes is `Conflict`, and a discard keeps the id as a
  tombstone that refuses later uploads; `forget_thread_blob` and discard remove the entry, after which the token
  answers 404, never other bytes.
- `SurfaceIcon`: named by the SHA-256 of its PNG (`surface_icons.rs` `store_png`). `NativeAppIcon`: named by a
  SHA-256 over the bundle path, icon file path, size and mtime (`app_icons/icon.rs` `cache_filename_for_source`), not
  over its bytes; `write_cached_png` renames over the name and an evicted name is extracted again (found by the C-Gate,
  so native icons stay revalidated).
- Mutable: `WorkspaceFile`, `ThreadMediaFile`, `HostMediaFile`, `ThreadReferencedFile` (paths that can change in
  place; strong `ETag` from size, inode, mtime and ctime).
- Before this slice `ThreadBlob` claims were never reused (`can_reuse ... ThreadBlob => false`, added in #5115 without
  a stated reason), so every re-mint (a reload: the web URL cache in `apps/web/src/assets/longLivedAssetUrls.ts` is in
  memory) produced a new URL and a full download. Remote claims (`remote.rs`) cap their cache life at the URL's life
  (`must-revalidate`) and stay as they are.
- Bot avatars already answered `private, max-age=31536000, immutable` (write-once `av_<uuid>` names) but were
  classified `NoStore` in the route table (their file only said no-store on errors).
- Web: a host-folded turn loads through `HostClient.expandFoldedTurn` (`packages/goat2-client/src/hostClient/threads.ts`),
  which already refuses a second call while a page is out or once the turn is loaded. A failed load left
  "Couldn't load work. Click to retry." on a collapsed row, but clicking it only opened the row without retrying
  (`useDeferredWorkLoading.ts` `useHostFoldLoading`).

## Decisions

- **Policy by source, exhaustive.** `AssetSource::is_content_addressed` (no wildcard: a new source must choose) drives
  the Cache-Control of every answer standing for the bytes (200, 206, HEAD, 304) through `OpenedAsset.immutable`.
  `private` keeps shared caches out; CSP, `nosniff`, CORS and the `no-store` refusals are unchanged.
- **Stable URLs for blobs.** A content-addressed claim is reused while it has more than half its hour left (as icons
  already were), so the immutable copy is actually hit after a reload. Tokens stay bearer capabilities for exactly one
  source, as icon and workspace tokens already were.
- **One value.** `IMMUTABLE_CACHE_CONTROL` lives in `goat2-host-assets` (the lower crate) and is re-exported by
  `goat2_host_ws::http_wire`; bot avatars use it.
- **Route lock.** New `Wire::Immutable` class (bot avatars). `immutable_problems`: outside comments, `use` items and
  `cfg(test)` items, a host production file that sends the constant must define a GET route classified `Immutable` or
  `Media`, an `Immutable` route's file must send it, and the value is spelled out only at its definition.
- **Row #29 keeps its name and 0-byte budget** (`media-revalidate-304`, budgets key) and now measures a reload through
  a modelled private cache (RFC 9111 + RFC 8246 `immutable`; Firefox and Safari revalidate fresh subresources on
  reload): the thread blob re-minted (same URL, immutable copy, 0 requests) and the workspace PNG revalidated (304,
  0 B). It also checks a validator-only client still gets a body-less 304 with the immutable header.
- **Hover prefetch.** `apps/web/src/lib/hoverPrefetch.ts` (pure) + `apps/web/src/hooks/useHoverPrefetch.ts`: mouse or
  pen (not touch) or keyboard `:focus-visible`; the Network Information check runs when armed and when the delay ends;
  one timer per control; cancelled on leave, press and blur; a stable React 19 ref callback's cleanup clears it on
  unmount (no new effect hook: the effect ratchets are frozen). `TurnFoldTimelineRow` prefetches only a collapsed,
  host-folded turn that is not loading and has not failed. New files sit outside `apps/web/src/components` (its file
  count is a countdown).
- **Failed loads.** Clicking a collapsed row whose load failed now opens it and retries; a failed background load stays
  quiet on the closed row (the error shows once the row is open).
- **Video recovery on a stable URL.** `MediaVideoPlayer`'s one automatic refresh after an error used to wait for a
  different URL; a thread blob now keeps its URL, so the player reloads the same URL in a fresh `<video>` (`key`) at the
  remembered position, and a second error shows the failure (C-Gate P2).
- **C-Gate (dual, pre-PR)** on `f8fbdb2b0a0`: Codex `xai/grok-4.7` xhigh PASS and Codex `anthropic/claude-opus-5-5`
  xhigh PASS, 0 P0/P1. Fixed in round 1 (`5b9abd6c5bb`): native icons out of the immutable set; video recovery; quiet
  background failures; a pointer leaving keeps a keyboard-armed load; the classifier matches `immutable` per string
  literal in any case and refuses an alias of the constant; #29 checks the PNG 304 keeps its strong `ETag`; the negative
  browser checks dispatch pointer events in one task (no Playwright timing). GOAT 1 (`916b5ccc1b2`, reviewers): user
  assets were `private, max-age=3600` or token-life `must-revalidate`, `immutable` only for hashed build files, and only
  HTML attachment URLs were kept stable ("image retries need fresh URLs"), which the video fix covers.
- **Merged `origin/goat2`** (`ddd2e438442`) into the branch before the PR (no conflicts); every gate below re-ran on the
  merged head.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/p14-2-immutable-blob-cache-fold-prefetch` | P14-2 lane | both pillars | see the PR head (2026-12-12) |

## Verification Proofs

Observed 2026-12-12 on this lane machine (macOS, Apple silicon):

- RED, production changes stashed and the new tests kept: wire row #29 failed (wire 49,185 B > ceilingWire 0; integrity:
  blob `private, max-age=3600`, a second mint named another URL, the repeat hit sent 1 request); the route classifier
  failed on `bot_avatar_http.rs` spelling out an immutable value; the two icon tests in
  `crates/goat2-host-assets/src/assets/tests.rs` read `private, max-age=3600`.
- RED, web: without the `TurnFoldTimelineRow` wiring, 3 of the browser cases failed (hover, Save-Data control, keyboard
  focus: "condition not met"); without the toggle change the failed-load case failed; without the `MediaVideoPlayer`
  reload, `timelineEmbeds.test.tsx` (attachment video minted through the host) failed (no `<video>` after the first error).
- GREEN: `cargo test -p goat2-host-assets --lib -- assets::` 65 passed (3 new in `cache_policy_tests.rs`);
  `cargo test -p goat2-host-ws --test route_wire_classification` 4 passed; `--test wire_budget` 5 passed (30
  scenarios, 0 violations); `vitest --project unit src/lib/hoverPrefetch.test.ts` 7 passed;
  `vitest --project browser src/timeline/foldHoverPrefetch.browser.test.tsx` 6 passed (three runs in a row);
  `timelineEmbeds.test.tsx` and `rowsFilter.test.ts` (the lifted `MessagesTimeline` adaptation is recorded) pass in both
  unit projects.
- Screenshots: the same scripted Chromium run (1440x900, page answers delayed 600 ms, 900 ms rest on the header, then a
  click, captured 100 ms later) on `origin/goat2` shows the work skeleton, on the head the opened work.
- `cargo fmt --all --check`; `cargo clippy --locked -p goat2-host-assets -p goat2-host-ws --all-targets --no-deps -- -D
  warnings`; `pnpm -r typecheck`; `pnpm check:ratchets` (0 React Compiler bailouts, effect counts unchanged,
  `web-components-dir-files` 713/713); `pnpm check:frontend --changed origin/goat2` (0 new); `node
  scripts/check-discipline.ts origin/goat2 HEAD` (0); `node scripts/check-surface-parity.ts` (0);
  `pnpm --filter @goat2/web build` (exit 0).
- Entry bundle: `node apps/web/scripts/check-entry-bundle.mjs` passes on the head and on `origin/goat2`'s
  `apps/web/src`; entry closure 9,514,211 -> 9,515,508 B raw (+1,297), 2,886,742 -> 2,887,327 B gzip (+585), under
  ENTRY_BUDGET 9,600,000 / 2,915,000 (the row lives in the entry closure).

NOT RUN: `cargo test --workspace`; clippy for a Windows target (none installed; toolchains are owner-only).
`apps/web/src/developerSettings.test.tsx` fails 4 diagnostic-bundle tests on this Mac on the head and on the base
`41e5670357f` alike (not touched here).

## Open Gaps

1. P3: remote asset claims (`remote.rs`) still cap the cache at the URL's life: the owner's answer does not say whether
   its source is content-addressed. A Pen 2 read could carry that bit later.
2. P3: other mints of the same blob within a token's first half hour now share one URL; after that a fresh URL is
   minted and downloaded once more (the claim lives an hour). A longer-lived blob URL would need a TTL decision.
3. P3: a URL is shared only while it has more than half of its hour left; after that a re-mint names a new URL and
   downloads once more (reviewers). Surface icons repair a same-name file of the wrong length by renaming over it (only
   disk corruption makes one).
4. P3: Chrome does not revalidate subresources on reload at all, so on Chrome the visible win is the stable URL (no
   second download after a reload); `immutable` matters for Firefox and Safari.
