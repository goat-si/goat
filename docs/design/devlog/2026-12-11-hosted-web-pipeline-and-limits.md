# Hosted Web Deployment Pipeline & Feature Parity Audit

## Goal

Ensure `nightly.app.trygoat.ai` (and future `app.trygoat.ai`) never silently stays stuck on a stale Cloudflare Pages deploy, surface the running hosted build stamp and live update availability in the UI, and close hosted-web parity gaps where features worked on desktop/loopback but broke or leaked state on the hosted origin.

## Baseline & Audit Evidence

- **Baseline commit:** `3aaaf1a367ffbcca143b21259acb17186612971a` (`origin/goat2`, 2026-12-11)
- **Live pipeline audit (observed now, 2026-12-11):**
  - `gh secret list -R goat-si/goat` showed `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` were absent prior to this lane.
  - `.github/workflows/web-app-deploy.yml` exited `0` silently on missing secrets for tag pushes (`goat2-v*`), causing every nightly tag push since 2026-12-07 to report green while skipping Cloudflare Pages uploads.
  - Cloudflare Pages project `goat2-web` (Direct Upload) had production branch `goat2` mapped to `nightly.app.trygoat.ai`, stuck on a 4-day-old deploy (`8e553ac4`, 2026-12-07). `app.trygoat.ai` had no DNS record or Pages custom domain configured.
  - Least-privilege Cloudflare API token `goat2-web-pages-deploy` (`Account -> Cloudflare Pages -> Edit` only) and `CLOUDFLARE_ACCOUNT_ID` were provisioned directly into `goat-si/goat` GitHub Actions repository secrets (zero-echo browser transfer) and verified via `gh secret list -R goat-si/goat` (names/timestamps only).
- **Codebase & host Pen router audit (inferred from reading code at `3aaaf1a367f`):**
  - `apps/web/public/_headers` duplicated `Cache-Control: no-store` across matching blocks (Cloudflare Pages appends rather than overrides unless `! Cache-Control` is set) and omitted `blob:` from `connect-src` and `media-src` entirely.
  - `apps/web/src/v1/seam/goat2/timeline/assetUrl.ts` returned host-relative `/api/assets/...` URLs directly, which resolved against the Cloudflare Pages origin instead of the E2EE Pen tunnel (`http://goat2.pen`) on hosted web.
  - `apps/web/src/hosted/hostedPenTransport.ts` used `makePenFetch` with default 8 MiB `bodyCap`, shared one `HostClient` across `activeNodeId` switches (risking cross-host thread/outbox/feed carryover), did not mark `4404` / repeatedly unreachable hosts offline for failover or `AllHostsOfflineScreen`, and did not check `entitlementExpiresAt` before dialing.
  - `apps/web/src/settings/AccountSettingsPage.tsx` polled loopback `/api/account/*` on hosted origins (denied by `crates/goat2-host-ws/src/ws/phone.rs:614` with 403 `owner_phone_pairing_required` on browser sessions).
  - `apps/web/src/settings/machines/MachineControls.tsx` displayed `window.location.origin + "/mcp"` (nonexistent on Cloudflare Pages), and `apps/web/src/requests/CodeCellApprovalContext.tsx` fetched `/api/threads/...` against Cloudflare Pages HTML when `hostHttpBase() === null`.

## Hosted Web Parity & Limitations Audit Matrix

| Area / Surface | Status | Details & Evidence |
|---|---|---|
| Deploy secret guard (`.github/workflows/web-app-deploy.yml`) | **Fixed** | Fails loud (`exit 1` + Step Summary) on missing Cloudflare secrets for `goat-si/goat` tag pushes and any `workflow_dispatch`; fork-safe (`::warning::` + `exit 0`) only on non-`goat-si/goat` tag pushes. Maps `vars.CF_PAGES_PROJECT_PROD` / `vars.CF_PAGES_PROJECT_NIGHTLY` via `env:`. |
| Build manifest & staleness UX (`build-hosted.mjs`, `hostedVersion.ts`, `HostedConnectionPill.tsx`, `AboutSettingsPage.tsx`, `branding.ts`) | **Fixed** | Emits `dist-hosted/version.json` (`commit`, `shortCommit`, `channel`, `builtAt`, optional `releaseTag`), verifies it at build and CI time, polls `/version.json` (`cache: "no-store"`, strict JSON check ignoring SPA/Access HTML, preserving `updateAvailable` across transient 5xx/HTML), and surfaces build stamp + `HostedUpdatePill` + Settings › About update reload. |
| CSP & Cache-Control headers (`apps/web/public/_headers`, `apps/web/scripts/build-hosted.mjs`) | **Fixed** | Adds `blob:` to `connect-src`, adds `media-src 'self' blob: data:`, deduplicates `Cache-Control: no-store` via `/*` inheritance, and detaches with `! Cache-Control` before immutable caching on `/assets/*`. |
| Hosted media & icon asset tunneling (`hostedHttp.ts`, `hostedPenTransport.ts`, `assetUrl.ts`, `assetUrls.ts`) | **Fixed** | Dedicated 50 MiB `assetHttp` Pen fetcher + 4-way client queue + in-flight dedupe + 768-entry LRU blob cache with strict `/api/assets/` path check, explicit non-wildcard MIME allowlist (blocking HTML/SVG/JS), `blobEpoch` guard, and `onClearHostedAssetBlobs` clearing `assetUrlCache` even when hooks are unmounted. |
| Multi-host isolation, failover & session expiry (`hostedSessionClient.ts`, `hostedPenTransport.ts`, `hostedRuntime.ts`, `hostedAuth.ts`, `HostProvider.tsx`, `hostedGate.tsx`) | **Fixed** | Per-`(session, activeNodeId)` `(HostedPenTransport, HostClient)` controller closes Host A before constructing Host B; tears down active dials and revokes blobs on `4404`/offline/disconnect; tracks per-host reachability (`PrimaryHubOfflineBanner` -> `AllHostsOfflineScreen` without relay hammering, full reset on Retry); enforces `entitlementExpiresAt` before dialing; wires `onSignOut` on both tier-gated branches and TopBar popover. |
| Settings › Account, Machines & Code-Cell Dialog (`AccountSettingsPage.tsx`, `MachineControls.tsx`, `CodeCellApprovalContext.tsx`) | **Fixed** | Account page reads signed-in hosted session without polling loopback `/api/account/*`; Machine details suppress bogus hosted-origin `/mcp` and show `E2EE Relay`; `fetchCodeCellScript` returns `null` cleanly instead of fetching SPA fallback HTML. |
| Host loopback-only control-plane routes (`/api/account/*`, `/api/fleet/*`, `/health`, `/api/mcp/oauth/*`, `/api/speech/{status,catalog,models/*}`, `/api/device/*`, `/help/docs`, `/diagnostics/problem-report`, `/api/threads/*/code-cell-scripts/*`) | **Genuine sandbox / Pen router limit** | Intentionally unmounted or browser-denied in `crates/goat2-host-ws/src/ws/phone.rs:440-648` (e.g. `/api/account/*` returns 403 `owner_phone_pairing_required` on browser sessions; OAuth callbacks require desktop loopback). Hosted UI gracefully omits or uses in-memory hosted auth equivalents. |
| Native OS / Electron bridges (local filesystem picker, desktop auto-updater, local terminal PTY, native tray/notifications) | **Genuine browser-sandbox limit** | Browser cannot access local disk or Electron IPC (`window.goat2Desktop === undefined`); hosted UI provides `goat2://open?node=...` native app handoff links. |
| Remote browser live view (`RemoteBrowserLiveView.tsx`, `Goat2BrowserHost.tsx`) | **Sibling-owned (untouched)** | Excluded per lane non-overlap boundary. |
| Composer folder drop & attachment upload (`folderDrop.ts`, composer upload) | **Sibling-owned (untouched)** | Excluded per lane non-overlap boundary (`phone.rs` mounts `/api/attachments/upload/{token}`). |
| Shared client / v1 package refactor (`packages/v1/`, `packages/goat2-client/src/shared/`) | **Sibling-owned (untouched)** | Excluded per lane non-overlap boundary. |

## Decisions

- **Per-host `HostClient` recreation (`hostedSessionClient.ts`):** Chosen over mutating `HostClientConnection` internals so `packages/goat2-client` stays untouched and Host A's threads, tool output, memory outbox, and feeds are guaranteed discarded when switching hosts.
- **Dedicated 50 MiB `assetHttp` fetcher + 4-way client queue (`hostedHttp.ts`, `hostedPenTransport.ts`):** Avoids touching `packages/v1/pen-protocol` while bypassing the default 8 MiB `PenFetch` parser cap and preventing `fetch-busy` failures against `PenFetcher`'s 16-waiter queue.
- **Callback registration (`onClearHostedAssetBlobs`) from `v1/seam/assets/assetUrls.ts` into `hostedHttp.ts`:** Preserves zero inward imports from `hosted/` into `v1/` (`web-v1-inward-imports` ratchet 0/0) while ensuring host switch, sign-out, and `4404` teardown immediately clear `assetUrlCache` even when no asset hook is mounted.
- **Independent A-Gate and C-Gate reviews:** Passed A-Gate in 2 rounds (resolved 6 P1s before build) and C-Gate in 2 rounds (resolved 3 P1s + 2 P2s with regression tests).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_hosted-web-pipeline-and-limits-v2` | Hosted web pipeline & limits lane | Pipeline hardening, `version.json` UX, hosted asset tunneling, multi-host isolation, hosted Settings parity | `3fb7d27009a77c511cbdf46ee0fa0cd7259c610e` (2026-12-11, PR pending merge) |

## Verification Proofs

Observed fresh on commit `3fb7d27009a77c511cbdf46ee0fa0cd7259c610e` (and preceding `29f52ee8be9`, identical except test `setTimeout` -> `queueMicrotask`/`vi.waitFor` cleanup):

- `actionlint .github/workflows/web-app-deploy.yml` -> exit 0 (0 warnings/errors).
- `VITE_GOAT2_COMMIT="$(git rev-parse HEAD)" VITE_GOAT2_CHANNEL="nightly" VITE_GOAT2_BUILT_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)" pnpm --filter @goat2/web build:hosted` + SRI/`_headers`/`version.json` workflow assertions -> exit 0 (`4 assets SRI-signed (sha384)`, `version.json` verified with exact commit `3fb7d27009a77c511cbdf46ee0fa0cd7259c610e`, `_headers` CSP/COEP/Cache-Control verified).
- `pnpm --filter @goat2/web exec vitest run --project unit --project unit-compiled src/hosted/HostedSecurity.test.ts src/hosted/HostedLiveAuth.test.tsx src/hosted/HostedWorkspace.test.tsx src/hosted/HostedSettingsParity.test.tsx src/v1/seam/goat2/timeline/assetUrl.test.ts src/v1/seam/assets/assetUrls.test.tsx src/settings/AboutSettingsPage.test.tsx src/settings/AccountSettingsPage.test.tsx src/requests/CodeCellApprovalContext.test.tsx` -> exit 0 (10 test files / 75 tests passed; `HostedLiveAuth.test.tsx` re-run fresh on `3fb7d27009a`: 13/13 passed).
- `pnpm -r typecheck` -> exit 0 (all workspace packages passed).
- `pnpm check:ratchets` -> exit 0 (all 39 ratchets PASS; `react-compiler-bailouts: 0/0`, `web-v1-inward-imports: 0/0`, `react-effect-hooks: 141/141`, `manual-memo-hooks: 37/37`, `use-render-phase-calls: 35/35`, `v1-seam-pkg-v1-imports: 201/201`).
- `pnpm check:i18n` -> exit 0 (`9 languages, 8927 keys, 0 missing keys, 0 problems`).
- `python3 scripts/v1-lift.py --check` -> exit 0 (`1571 lifted, 228 bridges, 69 externals, 0 problems`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`).
- Playwright visual smoke on `?fake=hosted-workspace` (light + dark), `?fake=hosted-all-offline` (dark), and compiled `dist-hosted/` bundle -> exit 0 (`pageErrors: []`, `/version.json` HTTP 200).
- Independent A-Gate (2 rounds -> `PASS`) and C-Gate (2 rounds -> `PASS`, 0 P0/P1 remaining).
- `NOT RUN:` Full Rust workspace tests (`cargo test --workspace`), mobile simulator builds, and live production deploy to `app.trygoat.ai` (out of scope; zero Rust or mobile files modified, production deploy explicitly prohibited).

## Open Gaps

1. **[P1 — Ops / Security, owner action]** `goat2-web.pages.dev` and `nightly.goat2-web.pages.dev` currently return HTTP 200 without Cloudflare Access protection ("Restrict previews" is off), while `nightly.app.trygoat.ai` is Access-gated. Enable Cloudflare Access on `*.goat2-web.pages.dev` or restrict preview deployments in Cloudflare Pages settings.
2. **[P2 — Ops, owner action]** `app.trygoat.ai` has no DNS record or Cloudflare Pages custom domain configured yet; set up custom domain + DNS (and optionally `CF_PAGES_PROJECT_PROD` repo variable if using a separate project) before cutting the first stable hosted web release.
3. **[P3 — Informational]** Cloudflare zone-level Web Analytics injects `static.cloudflareinsights.com/beacon.min.js`, which our strict CSP intentionally blocks; disable Pages Web Analytics on `goat2-web` if console CSP notices are undesired.
