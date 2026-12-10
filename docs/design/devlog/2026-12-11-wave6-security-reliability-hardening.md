# Wave 6 security and reliability hardening

## Goal

One PR against `goat2` that closes the five P1 findings of Corpus Master Spot-Check #4 on #5143
(media generation) and #5161 (GitLab native), plus four Wave 5 audit fix-forwards, each with a
test that failed before its fix.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `a0c7543f81` (2026-12-11). Findings are reported by the spot-check
and re-read in code at that commit:

1. Vertex Veo: `GOOGLE_VERTEX_LOCATION` is interpolated into the host part of the base URL and
   `GOOGLE_VERTEX_PROJECT` into the path before the bearer token is sent
   (`crates/goat2-host-media-gen/src/providers/google.rs` `run_video_vertex_veo`).
2. Idempotency: `IdempotencyCache` has `lookup`/`store` only, so two overlapping requests with one
   `clientRequestId` both reach the paid vendor (`idempotency.rs`, `service.rs`).
3. Cancellation: web and mobile media-gen `fetch` calls carry no `AbortSignal`, so a cancelled
   Media Studio job keeps its host semaphore slot (`apps/web/src/media-gen/api.ts`,
   `apps/mobile/src/features/media-gen/api.ts`, `crates/goat2-host-ws/src/media_gen_http.rs`).
4. Vendor JSON bodies are read with unbounded `resp.text()` (`providers/google.rs`, `providers/xai.rs`).
5. GitLab self-hosted instances under a URL subpath build API URLs from the origin only
   (`crates/goat2-host-forge/src/forge/native/providers/gitlab/cli_auth.rs`, `api.rs`).
6. Wave 5 fix-forwards: Cursor `probe_version_line` spawns with the host env; the mobile HTML
   preview exposes its bridge secret on `window`; the provider catalog cache hydrates without
   checking `account_digest`; `PoolPrimaryCard` keeps stale `done` feedback.

## Decisions

- Vertex: project IDs follow the GCP rule (6-30 chars, `^[a-z][a-z0-9-]{4,28}[a-z0-9]$`), locations
  `^[a-z0-9]+(-[a-z0-9]+)*$`; the formatted base must be `https://*.googleapis.com` with no userinfo.
  The mock-server override is a `#[cfg(test)]` field, so production builds cannot turn the check off.
- Idempotency: one owner per `(thread, operation, clientRequestId)` key, held by an RAII guard taken
  before inputs are read or a slot is acquired. A duplicate with the same fingerprint waits and gets
  the owner's result; a different fingerprint fails at once. Review round 1 (P1): when the owner fails
  or is cancelled, waiters get `idempotency_conflict` and never re-submit on their own, because the
  vendor may already have billed the first job; the key is freed for an explicit client retry.
- Cancellation: the host serves with plain `axum::serve` (`crates/goat2-host/src/server.rs`), whose
  HTTP/1 defaults drop the handler future when the client disconnects, so the fix is client-side:
  web and mobile Media Studio abort their request on unmount (closing the studio) and when a new
  job supersedes it; mobile's Pen tunnel already forwards the signal.
- Vendor bodies: 2 MiB for metadata and error JSON, twice the image cap for inline image JSON, and
  the base64 size of the video cap plus 2 MiB for inline video JSON; reads stop at the cap.
- GitLab relative URL root (item 5): not implemented. The forge helper (`gitlab.ts`) and GOAT 1
  (`hostOf`, `referenceAutolinks.ts` uses `url.origin`) are origin-only, so the native provider is
  already at parity; glab keys credentials by hostname with a separate `subfolder`. Real support is a
  new feature across the credential origin contract (`checked_metadata` requires path `/`), GitLab
  host detection, remote parsing, the HTTP client's origin binding and REST/GraphQL paths; three
  slices could not finish it and a partial matcher would ship unwired code. A test now pins that
  GitLab credentials bind to a bare origin. Follow-up: a separate feature lane if wanted.
- Catalog cache: a row whose account is known only hydrates the cache written for that account; a
  row with no account (signed out, disabled, cold start) keeps the last-known list, which is the
  cache's documented purpose.
- Mobile HTML bridge secret: kept in the preload closure and handed to the host bootstrap through a
  one-shot, non-writable `__goatTakeBridgeSecret`; the bootstrap still reads the legacy
  `window.__GOAT_BRIDGE_SECRET__` from older mobile builds.
- React Compiler bailouts already failing on the baseline (`ProtectedSecretValue`,
  `NewChatOrTerminalSheet`) are fixed here so the mobile coverage gate is green.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/e603e3ed` | Wave 6 lane | all items | see PR (2026-12-11) |

## Verification Proofs

Red-first (observed, failing before the fix, passing after):

- Concurrent duplicate image requests returned different attachment IDs (one vendor call each).
- Vertex project `-abcde` reached the provider; now refused before any request (mock hit count 0).
- Oversized xAI submit body reached the JSON parser; now `response too large`.
- Cursor/PATH `--version` probe: `GOAT2_PASSKEY_BRIDGE_TOKEN must be scrubbed`.
- Mobile HTML preload still assigned `window.__GOAT_BRIDGE_SECRET__`.
- Catalog cache hydrated another account's models; PoolPrimaryCard kept stale `done` (web, mobile).
- Web and mobile media-gen fetch received no `AbortSignal`.
- Owner failure let a waiter re-submit (`in_flight_conflict_and_cancellation_release_reservation`).

Guards that passed on the baseline and are proven to catch the regression: a dropped media job frees
its slot (fails when the permit is leaked); a host-ws HTTP disconnect drops the handler future.

Gates on `e776fb357f` (observed, Linux): `cargo fmt --all -- --check`; `cargo clippy --all-targets
-D warnings` on goat2-host-media-gen, -forge, -ws, -engines, goat2-engine-cursor, goat2-host-assets;
`cargo test` on the same crates (12, 587 + 1 ignored, 309, 165, 22, 245 lib tests, 0 failures);
`pnpm -r typecheck`; `pnpm check:ratchets`, `check:parity`, `check:i18n`; discipline 0 findings;
web media-gen and PoolBrainUi tests (13); mobile media-gen, pool, HtmlRenderWebView,
NewChatOrTerminalSheet, components/ui and full `reactCompilerCoverage` (1864). Independent review:
round 1 found 1 P1 (fixed above) and 1 P2 (open gap 1); round 2 found 0 P0/P1.

NOT RUN: mobile simulator/emulator boot and screenshot (no simulator or emulator on the Linux lane
machine); macOS and Windows host tests; full CI.

## Open Gaps

1. P2 (review round 1): a newer mobile build against an older host gets no bridge secret, so nested
   HTML renders do not switch on scrolling for overflowing content until the host updates.
2. Media-gen: after an ambiguous post-submission failure (poll timeout, disconnect) the vendor job is
   not resumed; resuming by vendor operation ID is a separate change.
3. GitLab relative URL root support (see Decisions).
