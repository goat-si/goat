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

## Active Branches/SHAs

## Verification Proofs

## Open Gaps
