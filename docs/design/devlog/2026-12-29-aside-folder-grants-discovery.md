# Track A Wave 2 — Lane F: Aside Folder Grants, Read-Only Discovery & Settings Diagnostics UI

## Goal
Wire Aside Remote Control folder grants (`settings.listFolderGrants` / `settings.revokeFolderGrant`), add bounded read-only Aside CLI discovery (`aside account list --json`, `aside host list --json`, `aside host profiles --json`) with strict non-secret/non-PII projection, and expose non-secret Aside diagnostics and folder grant revocation in Settings > Providers > Aside across all 9 locales without adding `ClientFrame` variants or modifying `crates/goat2-host-core/src`.

## Baseline & Architecture
- **Branch:** `feat/aside-folder-grants-and-discovery` (merged with `origin/goat2` @ `0cfe3c90dc`)
- **Zero-touch boundaries preserved:**
  - `crates/goat2-host-core/src/**`: 0 net lines/fields/locks/deps
  - `crates/goat2-host/src/**`: 0 net lines
  - `crates/goat2-contracts/src/**`: 0 new `ClientFrame` variants (Android 92-frame count intact)
  - `crates/goat2-aside-acp/src/{server.rs, remote_stream.rs, local_models.rs, commands.rs}`: untouched vs `origin/goat2`
  - Every modified production `.rs` file strictly `<= 1,000` lines (`cli.rs`: 967, `remote.rs`: 833, `providers/mod.rs`: 989)

| Layer | Paths (repo-relative) | Responsibility |
|---|---|---|
| Sidecar / Logic | `crates/goat2-aside-acp/src/{remote.rs, cli.rs, cli_discovery.rs, ext.rs, lib.rs}`, `crates/goat2-aside-acp/tests/folder_grants_and_discovery.rs` | Allowlisted `settings.listFolderGrants` & `settings.revokeFolderGrant`, `Url::path_segments_mut` + `validate_path_segment` / `validate_folder_grant_path` hardening, ambient `ASIDE_*` env scrubbing in discovery, strictly non-secret account/host/profile projection (zero email/userId/analyticsId/profilePath leakage), bounded 15s Remote Control budget, Vault fence `refuse_unasked()`. |
| Host Provider Config | `crates/goat2-host-engines/src/providers/{aside_config.rs, mod.rs}` | WAL-safe read-only resolver (`saved::read`) reading non-secret `apiUrl`/`asideAccount`/`asideProfile`/`asideHost` and server-side-only `apiToken` (gated on `secret_config`, redacted in `Debug`). |
| Host HTTP Bridge | `crates/goat2-host-ws/src/{aside_http.rs, aside_http_tests.rs, lib.rs, ws/peer/mod.rs}`, `Cargo.toml`, `crates/goat2-host-ws/Cargo.toml`, `Cargo.lock` | Local-UI (`auth_routing_router`) and Pen 2 peer (`PeerCapability::ManageSettings`) routes `GET /api/providers/aside/diagnostics` & `POST /api/providers/aside/folder-grants/revoke` with constant-time Bearer `ui_token` auth before body read, 16 KiB body cap, `Cache-Control: no-store` / `nosniff` / Origin-matched CORS, 1-hop `?machine=` proxy with `is_peer` loop guard, and bounded 15s serialized revocation. |
| Web UI & 9-Locale i18n | `apps/web/src/providers/{asideDiagnosticsStore.ts, AsideDiagnosticsPanel.tsx, AsideDetailsFields.tsx, AsideDetailsFields.test.tsx}`, `apps/web/src/i18n/translations/{en,de,es,fr,ja,ko,pt-BR,ru,zh}/providers.json` | Zero-`useEffect` `useSyncExternalStore` external store with stable `subscribeCache`/`snapshotCache` (abort-safe close/reopen & StrictMode safe), live cache invalidation on config saves, Recessed Precision progressive disclosure (`0.5px` hairlines, silent defaults, monochrome ink, destructive confirm dialog on revoke, omitted-grant and discovery-error surfacing), 26 new sorted i18n keys across all 9 locales, cleanly isolated in `AsideDetailsFields.tsx` for parallel merge compatibility. |

## Decisions & Review Findings Addressed
1. **HTTP settings bridge over `goat2-host-ws` (layer 6 -> layer 0 `goat2-aside-acp`) instead of new `ClientFrame` variants:** Reuses the `chrome_bridge_http` local + Pen 2 peer pattern (`PeerCapability::ManageSettings`), keeping `crates/goat2-host-core/src` and Android's 92-frame contract untouched while never transmitting `apiToken` across Pen 2.
2. **Opus 5.6 Round 1 review (`5f4915d6b9`) findings fixed before PR open:**
   - **P1-1:** Scrubbed ambient `ASIDE_API_TOKEN`, `ASIDE_API_URL`, `ASIDE_ACCOUNT`, `ASIDE_PROFILE`, `ASIDE_HOST` in `cli::run_discovery_json` before setting resolved instance values.
   - **P1-2:** Added `subscribeCache` / `snapshotCache` and entry deletion on last unsubscribe in `asideDiagnosticsStore.ts` so closing mid-load or StrictMode remounts never wedge at `loading`.
   - **P2-1..P2-8 & P3:** Optimistically cleared `revokingPath` and removed revoked grant on `POST` 200 before refresh; wired `invalidateAsideDiagnostics` into `AsideDetailsFields` config patches; added explicit `check_revoke_reply` and fail-closed `parse_folder_grants` with `folderGrantsOmitted` reporting; stripped email-like/path-like labels in `cli_discovery.rs` and used fixed per-kind discovery error messages in `ext.rs`; reused single `/remote/hosts` call within one 15s budget and bounded revoke lock wait; surfaced `discoveryErrors` in UI; removed unwired `dispatch_ext_method`; preserved trailing spaces in folder grant path validation; avoided misclassifying peer structured `404 not_found` as `remote_outdated`.

3. **Opus 5.6 Round 2 review (`cd33ac0194`, `APPROVED` — 0 P0 / 0 P1) P2 cleanups applied:**
   - **P2-A:** Rendered `folderGrantsOmitted` even when `folderGrants` is empty, suppressing `"No granted folders."` and counting omitted grants in the summary chip.
   - **P2-B:** Upgraded email detection to catch embedded emails (`Display Name <user@example.com>`), applied the same sanitizer to Remote Control `device_name`, and skipped account entries without usable IDs instead of guessing positional selectors.

## Verification Proofs
All commands below ran fresh on the final branch head:
- `cargo test --locked -p goat2-aside-acp`: **PASS** (39 unit + all integration suites incl. `folder_grants_and_discovery`, 0 failures).
- `cargo clippy --locked --all-targets -p goat2-aside-acp -- -D warnings`: **PASS** (0 warnings).
- `cargo test --locked -p goat2-host-engines --lib providers::aside_config`: **PASS** (2/2 passed).
- `cargo test --locked -p goat2-host-ws --lib aside_http`: **PASS** (2/2 passed).
- `cargo clippy --locked -p goat2-host-engines -p goat2-host-ws --lib -- -D warnings`: **PASS** (0 warnings).
- `cargo test --locked -p goat2-host --test vault_fence_starts`: **PASS** (`every_program_start_has_a_reason`, 1/1 passed).
- `pnpm --filter @goat2/web exec vitest run --project unit src/providers/AsideDetailsFields.test.tsx`: **PASS** (14/14 passed; also verified under React Compiler by Opus 5.6 review).
- `pnpm --filter @goat2/web exec vitest run --project unit --project unit-compiled src/providers/ src/test/entryIsolation.test.ts`: **PASS** (58/58 test files, 549+ tests).
- `pnpm --filter @goat2/web typecheck`: **PASS** (0 errors).
- `pnpm check:i18n`: **PASS** (9 languages, 17,000 keys, 0 missing, 0 problems, 0 hardcoded UI text).
- `pnpm check:ratchets`: **PASS** (0 violations across ratchets, layers, perf guards, unwired seams, and Recessed Precision invariants).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **PASS** (0 findings).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: **0**.
- Visual QA (`screen.tab()` on `?fake=aside-picker` at `1440x900` @ 2x DPR, Light & Dark): verified `0px` horizontal overflow, `0.5px` hairlines, silent collapsed default, expanded diagnostics/discovery/folder-grants layout, and destructive revoke controls.
- `NOT RUN:` Full `cargo test --workspace` and full `pnpm --filter @goat2/web test` across all 1,752 web test files (scoped crate/package suites ran locally per worktree discipline; full matrix runs on PR CI).
- `NOT RUN:` Live Remote Control `settings.listFolderGrants` / `settings.revokeFolderGrant` against production Aside cloud (requires a live user `ASIDE_API_TOKEN`; verified via mock Axum tRPC server integration tests in `goat2-aside-acp` and `goat2-host-ws`).
