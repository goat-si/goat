# 2026-12-10 — Account Management & Account Deletion UX (Web/Desktop + Mobile + Host)

- **Class**: C4 (Destructive account deletion, security boundary enforcement, Apple App Store 5.1.1(v) & Google Play User Data Policy compliance for GOAT 2 Pen accounts, cross-surface Web/Desktop + Mobile + Host HTTP/Pen wiring)
- **Base SHA**: `be05a99539b` (`origin/goat2`)
- **Owner Directive**: Complete full Account Management & Account Deletion UX across Settings > Account on Web/Desktop and Mobile.

## 1. 4-Layer Vertical Wiring Table

| Layer | Files / Modules | Responsibility | Verification |
|---|---|---|---|
| **1. Core / Logic** | `pen/internal/daemon/account.go` (existing, read-only), `crates/goat2-host-ws/src/account_manage_http.rs` | Pen owns `account.status`, `account.logout`, `account-unbind`, and 6-step `account.delete` (`delete_intent.json` + `account-deleted.hold`). Host adds per-`data_dir` mutation serialization (`tokio::sync::Mutex`), strict confirmation validation (`confirm`, `"DELETE ACCOUNT"`, verified `confirmEmail` on non-retry), active-run inspection (`Option<u32>` from `WsHost::host_status`), post-delete `account.status` reconciliation, and cache/state cleanup. | Rust unit & negative security tests in `crates/goat2-host-ws/src/account_manage_http_tests.rs` |
| **2. Contract / Transport** | `crates/goat2-host-ws/src/account_http.rs`, `crates/goat2-host-ws/src/account_manage_http.rs`, `crates/goat2-host-ws/src/ws/phone.rs`, `crates/goat2-host-ws/src/lib.rs`, `crates/goat2-host/src/pen_service.rs` (net <= 0 lines) | Additive `AccountStatusPayload` fields (`meshBound`, `deletionPending`, `pendingDeletionAccountId`, `pendingDeletionEmail`, `deletionHold`, `activeRunsCount`, `pushDevicesCount`). `POST /api/account/unbind` and `POST /api/account/delete` on local UI (`http_guard` + Bearer `ui_token`) and owner-paired phone router (`Phones::session_grant` ONLY — rejects unlisted `account_verified` browsers — requiring `PhoneTrustLevel::Owner` + `settings:write` + `orchestration:operate`). Zero `peer_router` or remote MCP exposure. | `cargo test -p goat2-host-ws -p goat2-host` |
| **3. Client / UI** | Web: `apps/web/src/auth/cloudAccount{Codec,Client,Manage}.ts`, `apps/web/src/settings/AccountSettingsPage.tsx`, `AccountProfileCard.tsx`, `AccountDangerZoneCard.tsx`, `AccountDeletionDialog.tsx`, `AccountDeletionPendingCard.tsx` + 9 locales. Mobile: `apps/mobile/src/features/settings/goat2AccountClient.ts`, `SettingsAccountRouteScreen.tsx`, `SettingsAccountDeleteRouteScreen.tsx`, `SettingsRouteScreen.tsx`, `SettingsRouteScreen.logic.ts`, `AccountMenuPopover.tsx`, `goat-settings-screens.ts`, `goat-settings-page-targets.ts`, `settings-search.ts` + 9 locales. | Full Account Management (profile, email, provider, masked/revealable + copyable Account ID, Early Access/Relay entitlement, mesh binding summary, sign out, unbind mesh, Danger Zone -> step-by-step Delete Account flow, honest partial-deletion retry recovery, in-flight timeout polling, offline-machine warning, clean post-deletion state + mobile `EnvironmentOwnedDataCleanup`). Zero files > 1000 lines; semantic tokens only. | Web Vitest + Playwright Light/Dark screenshots; Mobile Vitest (`catalogs.test.ts`, `hermesRuntimeSafety.test.ts`, account tests) |
| **4. App / Dogfood** | Isolated scratch `GOAT Dev` host + Web/Desktop UI + Release Hermes `GOAT Dev iPhone` Simulator paired over Pen | Live paired end-to-end verification of Account Management, Delete Account confirmation flow, partial-deletion retry UI, and all ratchets (`check:ratchets`, `check:i18n`, `v1-lift --check`, `check-discipline`). | Real Playwright & iOS Simulator screenshots uploaded via `scripts/pr-evidence-upload.sh` |

## 2. Architecture & Security Design (A-Gate R1 Hardened)

### 2.1 Transport & Authorization Boundaries
1. **Local Desktop/Web UI (`/api/account/*` via `auth_routing_router`)**:
   - Behind `http_guard::middleware` (`Host`, `Origin`, `Sec-Fetch-Site`) + constant-time `Authorization: Bearer <ui_token>`.
   - Core handlers (`handle_status`, `handle_logout`, `handle_unbind`, `handle_delete`) are split from HTTP auth/CORS wrappers so local and phone routers share exact business logic without sharing desktop bearer auth.
2. **Owner-Paired Mobile Phone (`/api/account/{status,logout,unbind,delete}` via `phone_router`)**:
   - Served exclusively over Pen `ServiceFrom::Client` streams on `phone_router` (never loopback TCP, no `http_guard`, no desktop bearer token).
   - Wrapped by `require_paired_phone` AND a dedicated `require_owner_phone_account_access` middleware that calls `Phones::session_grant(&client.id, &client.noise_pub)` directly (**NEVER** `client_session_grant`!).
   - Therefore, any unlisted `account_verified` browser client is rejected with `403 Forbidden`.
   - Admitted ONLY when the listed pairing has `trust_level == PhoneTrustLevel::Owner` AND includes BOTH `"settings:write"` and `"orchestration:operate"` scopes. Narrowed/read-only pairings are rejected with `403 Forbidden`.
   - `phone_router` NEVER mounts `/api/account/login`, `/api/account/login/complete`, `/api/account/login/handoff`, `/api/account/oauth/callback`, or `/api/account/redeem`.
3. **Remote Peers & Agents**:
   - `peer_router` (`crates/goat2-host-ws/src/ws/peer/mod.rs`) has zero `/api/account/*` routes and no peer WS frame for account deletion/unbind.
   - Remote MCP policy (`crates/goat2-host-mcp/src/mcp/remote_mcp_policy.rs`) rejects all `account.*` paths. No local MCP tool or agent control op exposes account management or deletion, and agent subprocesses have host runtime tokens scrubbed (`scrub_host_runtime_env`).
   - **Documented Residual (Pen Read-Only Boundary)**: Because `pen/internal/daemon/` is outside this slice's write scope (zero-overlap rule), Pen's same-user local `control.sock` continues to accept `account.logout` and `account-unbind` without HTTP confirmation and `account.delete` when supplied `confirm: true` + `confirmPhrase: "DELETE ACCOUNT"`.

### 2.2 Pen Cascade Passthrough, Serialization & Status Reconciliation
1. **Preserve Cascade `steps` on Error**:
   - In `SocketPenAccountClient::call` (`crates/goat2-host-ws/src/account_http.rs`), match `crates/goat2-host-cli/src/connect/pen_control.rs:171-176`: when Pen's JSON response contains a `steps` array (`val.get("steps").and_then(Value::as_array).is_some()`), return `Ok(val)` even if a top-level `error` string is also present, so `handle_delete` receives the full `DeleteAccountResult` (`completed`, `deleted`, `needsApproval`, `status`, `message`, `error`, `steps`).
2. **Per-`data_dir` Mutation Lock & Deleting-State Guard**:
   - A shared `Arc<tokio::sync::Mutex<()>>` (keyed by canonical `data_dir` across local and phone routers, or per-instance in mock tests) serializes `logout`, `unbind`, and `delete`.
   - Before running `login`, `login/complete`, `login/handoff`, `redeem`, `logout`, or `unbind`, check whether Pen reports `deleting == true`; if so, fail closed with `409 Conflict` (`error: "account_deleting"`).
3. **Additive `AccountStatusPayload` Fields (Raw Pen Inspection)**:
   - Even in the `deleting == true` branch (where `authenticated` stays `false` and `account` stays `None`), extract from the raw Pen JSON:
     - `meshBound: bool` (`bound`)
     - `deletionPending: bool` (`deleting`)
     - `pendingDeletionAccountId: Option<String>` (`accountId` while `deleting == true`)
     - `pendingDeletionEmail: Option<String>` (from `email` or `account_identities[].email` while `deleting == true`, informational only)
     - `deletionHold: bool` (true iff `<data_dir>/pen/account-deleted.hold` exists; NEVER treated as `deletionPending`, surfaced only as an informational note that managed relay stays down until next sign-in)
     - `activeRunsCount: Option<u32>` (`WsHost::host_status().map(|s| s.admission.running.saturating_add(s.admission.waiting))`; `None` when unknown, NEVER unwrapped to `0`)
     - `pushDevicesCount: u32` (`pushDeviceIds.len()`)
4. **Server-Side Confirmation Validation (`POST /api/account/delete`)**:
   - Request body: `{ confirm: bool, confirmPhrase: string, confirmEmail?: string, disconnectRelay?: bool }`.
   - Reject missing/false `confirm` or `confirmPhrase != "DELETE ACCOUNT"` (exact match, no silent coercion; trim only leading/trailing spaces if needed -> actually require exact `"DELETE ACCOUNT"` matching Pen's `account.go:1825`) with `400 Bad Request` (`error: "confirmation_required"`).
   - Fetch raw Pen `account.status` first:
     - If `!signed_in && !bound && !deleting` -> `409 Conflict` (`error: "no_account_to_delete"`).
     - If `!deleting` AND raw Pen `account.status` has a non-empty verified email (`email` or `account_identities[].email`): require `confirmEmail` in the request body to match case-insensitively (trimmed) -> else `400 Bad Request` (`error: "confirmation_email_mismatch"`).
     - If `deleting == true` (pending-deletion retry) or no email exists on the account: `confirmEmail` is not required; `confirm: true && confirmPhrase == "DELETE ACCOUNT"` is the gate.
5. **Post-Delete Truthful Branching (No Lying About Outcome)**:
   - Call Pen `op: "account.delete"` with `PEN_DELETE_TIMEOUT = Duration::from_secs(45)` (`disconnectRelay: true`).
   - On Pen timeout (`PenAccountError::Unavailable` with timeout): do NOT assume failure or clear caches; return `504 Gateway Timeout` (`error: "account_deletion_timeout"`, `inFlight: true`) so clients poll `GET /api/account/status` instead of firing a duplicate cascade.
   - If Pen returns `Err(PenAccountError::Refused(msg))` OR `Ok(val)` containing `"currently being deleted"` (in-flight lock race, which Pen returns without `steps`): return `409 Conflict` (`error: "account_deletion_in_progress"`, `inFlight: true`), NOT pending-retry; client polls `GET /api/account/status`.
   - If Pen returns `needsApproval: true`: return `400 Bad Request` (`error: "confirmation_required"`).
   - Otherwise, ALWAYS re-read raw Pen `op: "account.status"` directly (NEVER using the anonymous fallback on error!):
     - **If the `account.status` re-read fails (`Err(_)`)**: DO NOT clear caches and DO NOT assume deleted or blocked! Return `504 Gateway Timeout` with `{ error: "account_deletion_status_unknown", inFlight: true, message, steps }` so clients poll `GET /api/account/status`.
     - **Build `post_status` ONLY from a successful Pen `account.status` JSON**, define `remote_delete_succeeded` as step `"delete_remote_account"` having `status == "ok"` OR (`status == "skipped"` AND `detail` is `"already deleted remotely in prior attempt"` or `"no login service or account id configured"`) — explicitly `false` for `status == "failed"` or the hold-file skip (`"blocked: the relay hold could not be persisted; nothing deleted"`), then branch:
       1. **`post_status.deletion_pending` (`deleting == true`)** (`delete_intent.json` persisted — e.g. `delete_remote_account` failed offline/timeout): do NOT clear caches; return `502 Bad Gateway` with `{ error: "account_deletion_incomplete", message, deleted: false, completed: false, deletionPending: true, steps, status: post_status }`.
       2. **`!post_status.deletion_pending && !post_status.authenticated && remote_delete_succeeded`**: account deletion FINISHED — even if `post_status.mesh_bound == true` (e.g. `unbind_mesh_account` failed due to `requireV11` / offline peer after remote delete succeeded!). Clear host caches (`redeemed_cache`, `last_seen_account_id`, `login_prior_accounts`, `pending_handoffs`) and `<data_dir>/account/state.json`. Return `200 OK` with `{ deleted: true, completed: result.completed, deletionPending: false, steps, partialWarnings, status: post_status }`, where `partialWarnings` lists any failed late cleanup steps (push revoke, mesh unbind). When `post_status.mesh_bound == true`, UI offers **"Finish unbinding mesh"** (`POST /api/account/unbind`), NEVER re-calling `POST /api/account/delete` and NEVER claiming nothing was deleted.
       3. **`!post_status.deletion_pending && !remote_delete_succeeded && (post_status.authenticated || post_status.mesh_bound)`** (hold-file abort where nothing was deleted and local account/binding stayed intact): do NOT clear caches; return `503 Service Unavailable` with `{ error: "account_deletion_blocked", message, deleted: false, completed: false, deletionPending: false, steps, status: post_status }`. Nothing deleted, no pending card.
       4. **Any other unexpected combination**: do NOT clear caches and do NOT claim "nothing deleted" or "deleted"; return `502 Bad Gateway` with `{ error: "account_deletion_incomplete", message, deleted: false, completed: false, deletionPending: false, steps, status: post_status }`.
6. **Unbind Mesh (`POST /api/account/unbind`)**:
   - Requires `{ confirm: true }` -> else `400 Bad Request` (`error: "confirmation_required"`).
   - Serialized under `account_mutation_lock`; returns `409 account_deleting` if `deleting == true`.
   - Calls Pen `op: "account-unbind"`. On success, clears host caches & `<data_dir>/account/state.json`, re-reads `account.status`, and returns `200 OK` with `{ unbound: true, status: post_status }`.

### 2.3 Web/Desktop & Mobile UX + Store Policy Scope
- **Web/Desktop (`apps/web/src/settings/` + `apps/web/src/auth/cloudAccountManage.ts`)**:
  - `AccountSettingsPage.tsx` refactored under ~550 lines by extracting `AccountProfileCard.tsx`, `AccountDangerZoneCard.tsx`, `AccountDeletionDialog.tsx`, and `AccountDeletionPendingCard.tsx`.
  - Uses semantic CSS variables only (`var(--signal-danger)`, `var(--goat2-danger)`, `var(--goat2-danger-border)`, `var(--goat2-surface)`, etc. — zero raw hex colors in new components).
  - Zero new unjustified `useEffect` hooks and zero React Compiler bailouts.
  - **Before you delete**: Clear 2-part breakdown: (1) permanently deleted (GOAT Cloud account, relay entitlement, cloud login links, remote push tokens, mesh account binding; plus honest note that offline machines may keep local sessions until they reconnect or sign out locally), (2) stays locally on your computer (local projects, git repositories, local thread history in `~/.goat2`).
  - **Safety friction**: active runs warning when `activeRunsCount > 0` (omitted when `0`, neutral note if unknown), acknowledgement checkbox, typed email (when non-retry and email exists) + typed `DELETE ACCOUNT` phrase.
  - **In-flight timeout / 409**: polls `GET /api/account/status` rather than retrying `POST /api/account/delete`.
  - **Partial failure (`deletionPending`)**: dedicated `AccountDeletionPendingCard` showing failed steps and "Retry completing deletion" CTA.
  - **Clean post-deletion**: signed-out state with calm confirmation banner (including any `partialWarnings` if push/offline peer cleanup had a warning) + `deletionHold` informational note + clean "Sign in" button (`ClaimOwnerLineage` safe).
- **Mobile (`apps/mobile/src/features/settings/`)**:
  - `goat2AccountClient.ts` uses `penAwareFetch("http://pen.invalid/api/account/...")` with zero Hermes-unsafe top-level APIs (`Intl.PluralRules`, `structuredClone`, `URL.canParse`, `crypto`).
  - `SettingsAccountRouteScreen.tsx` & `SettingsAccountDeleteRouteScreen.tsx` registered in `goat-settings-page-targets.ts` and `goat-settings-screens.ts`, reachable from `Settings > Account` (via `showGoat2AccountRow` in `SettingsRouteScreen.logic.ts`) and `AccountMenuPopover.tsx`.
  - After completed delete or unbind on mobile, runs `Persistence.EnvironmentOwnedDataCleanup.clear(environmentId)` (from `layerEnvironmentOwnedDataCleanup`, 5s per-step timeout, isolated failures, non-blocking) so mobile outbox, drafts, composer errors, bot session, Pen direct addresses, and push token registration are cleaned up cleanly.
  - **Store Policy Scope Note**: Satisfies Apple App Store Guideline 5.1.1(v) and Google Play User Data Policy for GOAT 2 Pen accounts (in-app account management & deletion flow directly in Settings with clear remote vs. local data separation). Legacy v1 Clerk mode (`hasCloudPublicConfig() && !isGoat2HostMode`) is outside this slice.

### 2.4 Ratchet & File-Budget Plan
- `crates/goat2-host/src/pen_service.rs`: wire `account_data_dir` in `PhoneServices` while trimming verbose comments so net lines in `crates/goat2-host/src` stay `<= 0` (ceiling 14355).
- `crates/goat2-host-core/src`: zero edits (`host-core-src-lines` net `0`).
- New Rust files: `crates/goat2-host-ws/src/account_manage_http.rs` (`< 700` lines), tests in `crates/goat2-host-ws/src/account_manage_http_tests.rs` (`*_tests.rs` excluded from production line ratchet).
- Web TS/TSX: new client actions in `apps/web/src/auth/cloudAccountManage.ts` (`cloudAccountClient.ts` stays `< 950` lines), all UI components `< 450` lines, `AccountSettingsPage.tsx` `< 650` lines (`file-lines-over-1000 = 0`).
- 9 locales (`en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`) across BOTH Web and Mobile (`pnpm check:i18n` = 0 missing, Mobile `catalogs.test.ts` = 0 missing).

## 3. A-Gate / C-Gate / Verification Log
- [x] Phase A Round 1: `thr_1269ca89e06bd0f8cf6ca6a0c1cfaf29` (`codex / xai/grok-4.7 xhigh`) — **BLOCK** (3 P0 + 8 P1 + 4 P2). All 15 items resolved in §2 above.
- [x] Phase A Round 2: `thr_1269ca89e06bd0f8cf6ca6a0c1cfaf29` (`continueFrom`) — **BLOCK** (0 P0, 2 P1: 503 vs 200+partialWarnings when unbind fails after remote delete, and failed status re-read returning 504 instead of anonymous 200). Both resolved in §2.2 item 5.
- [x] Phase A Round 3: `thr_1269ca89e06bd0f8cf6ca6a0c1cfaf29` (`continueFrom`) — 1 remaining P1 predicate refinement (`remote_delete_succeeded` naming the exact `skipped` details and making 503 an AND with intact local account). Applied in §2.2 item 5 above; A-Gate 3-round cap reached, proceeding to Phase B with fresh C-Gate audit post-build.
- [x] Phase B: End-to-end implementation across Rust host/phone boundary (`crates/goat2-host-ws`, `crates/goat2-host`), Web (`apps/web/src/auth/cloudAccountManage.ts`, `AccountProfileCard.tsx`, `AccountDeletionPendingCard.tsx`, `AccountDangerZoneCard.tsx`, `AccountDeletionDialog.tsx`, refactored `AccountSettingsPage.tsx`), Mobile (`goat2AccountClient.ts`, `SettingsAccountRouteScreen.tsx`, `SettingsAccountDeleteRouteScreen.tsx`, settings/menu/search wiring), and all 9 locales (`en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`).
- [x] Phase C: Fresh independent C4 C-Gate (`thr_62dbbfd02a0740e594c9adbfcb1ad50e`, `codex / xai/grok-4.7 xhigh`) — **`VERDICT: APPROVE`** (`0 P0`, `0 P1`).
  - **Known P2/P3 follow-ups (recorded per C-Gate; non-blocking)**:
    - P2: `reject_if_deleting` currently treats Pen status read errors as non-deleting (Pen still refuses `login`/`redeem` while `isAccountDeleting()`, though `AccountLogoutContext` does not); future hardening can fail closed (`503`) on status-read error inside mutating handlers.
    - P2: 45s delete timeout drops the per-`data_dir` mutex while Pen may still finish `DeleteAccountCascade` (Pen still blocks a second delete via `beginAccountDeletion`).
    - P3: If `data_dir` is `None` (tests only; production always passes a real `data_dir`) or map mutex poisons, callers get private locks; after 15 status polls web/mobile clear `inFlight` (still requires manual confirm); mobile awaits 5s-capped cleanup before `goBack()`; fake-mode unbind/delete uses `activeRunsCount: 0` (live parser keeps `null`).
  - **GOAT 1 parity note**: GOAT 1 (`packages/v1/client-runtime/src/relay/accountDeletion.ts:28-90`, `errorPresentation.ts:31,114-128`) splits Clerk relay erase from identity deletion and reports unacked host counts. GOAT 2 uses Pen's 6-step cascade (`partialWarnings` + still-bound mesh `Finish unbinding mesh` recovery), polls on 504 instead of immediate retry, and runs the same `EnvironmentOwnedDataCleanup.clear` (`apps/mobile/src/connection/environment-owned-data-cleanup.ts:12-48`) on mobile after delete/unbind completion.
- [x] Phase C: Visual audit & fresh verification runs:
  - Rust: `cargo test -p goat2-host-ws --lib -- account_http phone_account_routes` (**18/18 passed**), `cargo clippy -p goat2-host-ws -p goat2-host --tests -- -D warnings` (**0 warnings**), `target/debug/deps/*.dSYM` (**0**).
  - TypeScript: `pnpm -r typecheck` (**exit 0** across all workspace packages).
  - Web Vitest: `AccountSettingsPage.test.tsx`, `AccountSettingsPage.owner.test.tsx`, `AccountDeletion.test.tsx`, `CloudAuthGate.test.tsx` (**4 files, 38/38 passed**).
  - Mobile Vitest: `catalogs.test.ts` (8/8), `SettingsRouteScreen.logic.test.ts` (7/7), `SettingsAccountRouteScreen.test.tsx` (2/2), `colorClassCoverage.test.ts` (7/7), `hermesRuntimeSafety.test.ts` (4/4), `safeGT.hermes.test.ts` (2/2), `AccountMenuPopover.test.tsx` (9/9) (**all passed**).
  - Ratchets / Hygiene: `pnpm check:ratchets` (**all 38 ratchets PASS**, `file-lines-over-1000 = 0`, `react-compiler-bailouts = 0`, `goat2-host-src-lines = 14344 / 14355` net -4, `host-core-src-lines` net 0), `pnpm check:i18n` (**9 locales, 8143 keys, 0 missing, 0 new hard-coded UI text**), `python3 scripts/v1-lift.py --check` (**0 problems**), `node scripts/check-discipline.ts origin/goat2 HEAD` (**0 findings**).
  - Web Playwright Light/Dark screenshots: captured `Settings > Account` (Light & OLED Dark), Delete Account confirmation dialog (Light & OLED Dark — fixed dark scrim & white-on-crimson CTA contrast after visual inspection), and Pending Deletion recovery card (OLED Dark — removed duplicate empty `Account status` card after visual inspection).
  - Mobile Release Hermes `GOAT Dev iPhone` Simulator screenshots: built `GOAT2.app` (`production`, `CFBundleVersion: 20261210`, ad hoc signed with verified `keychain-access-groups`), paired over live Noise_IK Pen tunnel (`:47199`) to an isolated scratch `goat2-host` + seeded signed-in `goat2-pen` (`alex.rivera@example.com`, `Pro`), verified **0 JS errors** on cold boot and across `goat2://settings/account` + `goat2://settings/account/delete`, and captured both live screens. (`device.open` + `device.close` used via GOAT MCP `goat_run`; UI navigation used `xcrun simctl openurl` + `simctl io screenshot` fallback because `goat_screen_run` is disallowed by coordinator Antigravity ACP harness safety guidance.)
- [x] Phase D: PR opened against `goat2` (not merged), all 7 screenshots uploaded via `scripts/pr-evidence-upload.sh`, PR linked via `pull_request.link`, and reported via `origin.report`.

### NOT RUN
- Full cross-platform CI (`scripts/ci-full.sh`), full `cargo test --workspace`, Android emulator visual run, and live Clerk v1 cloud mode (outside GOAT 2 Pen scope).
