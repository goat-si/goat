# Onboarding, First-Run, Pairing & Provider Setup Full-Corpus Audit (Wave 1)

- **Date:** 2026-12-16
- **Baseline commit:** `origin/goat2` @ `de5ec10b87c869a47bafe06c7725a2497289ba5c` (GOAT 1 reference: `origin/dev` @ `bd37d35b333b06b79ef3de8c69716730300e1510`)
- **Scope:** Clean-room 4-pillar audit of GOAT 2's first-5-minutes experience across Desktop, Web, Mobile, and Rust host/engines, cross-referenced against the internal ADE corpus (`000_goat/000_north-star/{059,060,063,066,069,074,077,079,098}`, `200_ade/{201_antigravity,202_claude,203_codex,204_cursor,215_aside,218_t3code}`) and live `trygoat.ai` documentation.
- **Outcome summary:** **0 P0**, **12 P1** (7 Desktop/Web/Rust fixed in this Wave 1 PR + 1 policy clarification for owner + 1 lifted-v1 follow-up i18n wave + 3 Mobile tracked for Wave 1B with Release iOS simulator evidence), and **20+ P2** findings (3 adjacent P2s also fixed in Wave 1).

---

## 1. Corpus & Live-Site Comparison Takeaways

1. **Tailscale & Pen 2 coexistence (`079`):** Previously identified traps `RC-2` (dead unreachable `<li>` rows) and `RC-3` (Tailscale peers hidden outside `CodeJoinGate`) are fixed (`apps/web/src/onboarding/OnboardingJoinPeer.tsx:389-401`, `apps/web/src/fleet/useAddMachine.tsx:79`).
2. **Account gate escape-hatch discipline (ADE benchmark vs `CloudAuthGate`):** Across ADE benchmarks, first-run sign-in overlays never trap a local-only user or ambush a welcome wizard mid-step. GOAT 2 currently violates both on waitlisted accounts and slow Pen startups (`P1-ONB-01`, `P1-ONB-02`).
3. **Provider setup & auth (`063`, `074`, `077`, GOAT 1 parity):** Slow-probe protection, Codex redaction, OAuth callback binding, Antigravity account switch cleanup, and ACP Registry flows are solid. However, Cursor has 3 concrete auth/lifecycle gaps (`P1-AUTH-01`, `P1-AUTH-03`, `P1-AUTH-04`), and New Chat auto-selection still picks explicitly logged-out providers like Pi and Claude (`P1-AUTH-02`).
4. **Mobile & Remote pairing (`059`, `060`, `069`, `trygoat.ai`):** QR v1/v2, 6-digit SAS derivation (independently verified 2,048/2,048), invite single-use protection, Android cold-start deep links, and hub failover are solid. Two real P1 bugs remain: Mesh Join QR refresh pairs the new challenge with the stale `qrRequestId` (`P1-PAIR-01`), and mobile "Change hub" via Pen QR never saves the new hub or triggers old hub removal (`P1-PAIR-02`). Additionally, `trygoat.ai` Home/Download documents **`Settings › Machines › Devices that can connect › Pair a device`**, whereas several in-app strings and `docs/user-guides/connecting-computers.md` still reference nonexistent `Settings › Machines › Devices` or conflate USB Phone Use (`Settings › Phone & Devices`).
5. **i18n & Empty States (`066`, `098`):** Web domain catalogs (11,394 keys × 9 locales), lifted GOAT 1 web catalog (3,831 keys), and mobile catalog (4,703 keys) have **0 missing keys**. Web `bot-home`, `BoardOverview`, `V1SideChatSurface`, and `DraftHeroHeadline` are clean and token-compliant. Remaining English leaks in Korean live outside the current hardcoded-text scanner scope: mobile first-thread & Bot Home (`P1-I18N-01`, `P1-I18N-02`) and lifted GOAT 1 web components on New Thread details/sidebar (`P1-I18N-03`).

---

## 2. Verified Findings Ledger

### P1 Findings (Release-Blocking / High-Impact First-5-Minutes Bugs)

| ID | Pillar | Area | Exact `path:line` | Summary & Root Cause | Wave 1 Status |
|---|---|---|---|---|---|
| **P1-ONB-01** | P1 | CloudAuthGate Waitlist | `apps/web/src/auth/CloudAuthGate.tsx:172,928`; `apps/web/src/auth/cloudAccountClient.ts:270-271` | Waitlisted Google/GitHub sign-ups see a full-screen modal with no "Continue without signing in" / local-use button; `emitAuthenticatedStatus` also resets `skippedLocal=false` on refresh. Couples relay waitlist to local use. | **Fixed in Wave 1** |
| **P1-ONB-02** | P1 | Slow Pen Startup & Retry | `apps/web/src/auth/cloudAccountClient.ts:102,296-308,384-400`; `apps/web/src/app/Workspace.tsx:940-941` | While initial `/api/account/status` is `loading` (`data === null`) during Pen warm-up (up to ~28 s), `FirstRunIdentityGate` and `CodeJoinGate` mount and then get ambushed when the gate appears. Clicking manual "Retry connection" never resets `penRetryAttempts`, causing immediate failure without retries. | **Fixed in Wave 1** |
| **P1-AUTH-01** | P2 | Cursor Change Account | `crates/goat2-engine-cursor/src/auth.rs:194-209,318-341`; `crates/goat2-engine-cursor/src/stored_sign_in.rs:233-258`; `crates/goat2-engine-cursor/src/flavor.rs:90-102` | Successful Cursor browser sign-in ("Change account") verifies the fresh CLI login via `instance_command` (`status`) but never clears GOAT's legacy stored SDK browser sign-in file (`stored_sign_in`), so subsequent probes and sessions keep injecting the old account's `CURSOR_API_KEY`. | **Fixed in Wave 1** |
| **P1-AUTH-02** | P2 | New Chat Logged-Out Auto-Select | `apps/web/src/newThreadDraft.ts:111-119`; `apps/web/src/providers/defaultSelection.ts:41-49`; `apps/web/src/threads/thread-mode/useThreadSelectionModes.ts:35-44` | `firstHealthyProviderSelection` falls back to any enabled provider with models even when signed out (`pi`, `claudeAgent`), and `startableSelection` only rejects `status === "error" && !installed`, letting New Chat auto-select and submit to explicitly unauthenticated/expired providers (while `ModelChip` marks them Needs sign-in). | **Fixed in Wave 1** |
| **P1-AUTH-03** | P2 | Cursor Alt Auth Hidden | `apps/web/src/providers/ProviderDetail.tsx:308-345,428-463`; `crates/goat2-engine-cursor/src/auth.rs:185-248` | `ProviderDetail` hides `flow.methods` (e.g., Cursor API key alternative) in the idle state; if default browser sign-in returns `Err` before creating a failed flow state (headless/remote), the user is stuck retrying browser login with no way to pick API key. | **Fixed in Wave 1** |
| **P1-AUTH-04** | P2 | Cursor Auth Verify Hang & Cancel | `crates/goat2-engine-cursor/src/auth.rs:138-156,309-327,610-621` | `STATUS_VERIFY_TIMEOUT` wraps only `child.wait()`, not `reader.await` (hangs indefinitely if a grandchild inherits stdout); active flow is removed from `self.active` *before* `Verifying`, so clicking Cancel in the UI fails with "This sign-in is no longer active". | **Fixed in Wave 1** |
| **P1-AUTH-05** | P2 | Policy / Architecture | `AGENTS.md:275` vs `crates/goat2-host/tests/remote_provider_flows.rs:450-486`, `docs/design/devlog/2026-12-07-remote-provider-flows.md:22` | Remote API-key entry sends one-time user-entered credentials over Pen 2 to the owning machine (intentionally tested, never persisted on Home), which conflicts with the blanket sentence "credentials and tokens never cross Pen 2" in `AGENTS.md:275`. No unauthorized leak found. | **Owner Policy Decision** (documented; do not break working remote API-key entry without owner sign-off) |
| **P1-PAIR-01** | P3 | Mesh Join QR Refresh | `crates/goat2-host-ws/src/account_pending_http.rs:296-307`; `apps/web/src/auth/cloudAccountApi.ts:235-247`; `apps/web/src/auth/cloudAccountClient.ts:722-736`; `apps/web/src/auth/meshJoinQrUri.ts:28,56-63` | Host `post_join_qr_refresh` maps Pen's rotated `qrRequestId` into `"requestId"` and omits `"qrRequestId"`. Web reads `qrRequestId: null`, preserves the stale `qrRequestId` in state, and `meshJoinQrUri` encodes the stale ID with the new `qrChallenge`, causing mobile approval to fail with `qr_challenge_not_found`. | **Fixed in Wave 1** |
| **P1-PAIR-02** | P3 | Mobile Change Hub (Pen QR) | `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:436-455,506-512,733-742` | Completing Pen QR pairing in `change-hub` mode calls `refreshPenMachines()` and closes without calling `rememberHubEnvironment()` or `finishHubPairing()`, leaving the old hub selected and never offering removal. | **Wave 1B (Mobile)** (requires Release iOS Simulator evidence; `GOAT Dev iPhone` currently booted by another lane) |
| **P1-I18N-01** | P4 | Mobile First Thread KO | `apps/mobile/src/features/threads/DraftThreadHeader.tsx:47,51`; `ThreadDetailScreen.tsx:1925-1933`; `NewTaskDraftScreen.tsx:1105`; `ThreadNavigationSidebarEmpty.tsx:30-50` | Mobile first-thread header (`"New thread"`), composer placeholder (`"Ask anything"`), branch loader, and sidebar empty states bypass `useSafeGT()`. | **Wave 1B (Mobile)** |
| **P1-I18N-02** | P4 | Mobile Bot Home KO | `apps/mobile/src/features/goat-bot/mobileBotSuggestions.ts:44-63`; `MobileBotSuggested.tsx:48,89,93`; `MobileBotWork.tsx:547,596,599,605,705-709,882,887` | Mobile Bot Home suggested onboarding cards and work/routine sections bypass `useSafeGT()` and split English possessives across JSX. | **Wave 1B (Mobile)** |
| **P1-I18N-03** | P4 | Web Lifted GOAT 1 New Thread & Sidebar KO | `apps/web/src/v1/components/ProjectScriptsControl.tsx:161,177,192`; `BranchToolbar.tsx:264,292,411,444`; `environment.ts:9-13`; `SidebarThreadRow.tsx:384-414` | Lifted GOAT 1 web components excluded from `web-i18n-hardcoded.ts` render English labels on New Thread details/toolbar and sidebar drag badges in Korean locale. Note: `BotTimelineOverlay.tsx:42-44` queries English `aria-label="Copy message"/"Copy table"` and must move to `data-*` before translating those buttons. | **Follow-up i18n wave** (lifted v1 files require v1-lift/check-web-flat coordination; `BotTimelineOverlay` prerequisite tracked) |

---

### P2 Findings (Selected High-Impact P2s Fixed in Wave 1; Remainder Tracked)

| ID | Pillar | Location | Summary | Wave 1 Status |
|---|---|---|---|---|
| **P2-ONB-01** | P1 | `apps/web/src/app/Workspace.tsx:657`; `crates/goat2-host-core/src/core/commands/ws_host/pool_status.rs:60-77` | Auto Hub cold start & remote Hub offline both render generic `"This thread cannot accept input right now."` in Bot Home instead of calm startup/waiting copy. | Tracked (needs `PoolSnapshot` contract update + runtime solo Pen-off verification) |
| **P2-ONB-02** | P1 | `apps/web/src/auth/CloudAuthGate.tsx:201,215`; `apps/web/src/app/Workspace.tsx:869,988` | Private `dismissedAfterUnlock` in `CloudAuthGate` can disagree with `Workspace`'s `authGateBlocking` if gate re-arms for the same `accountId`, rendering a blank window. | **Fixed in Wave 1** (`CloudAuthGate` resets `dismissedAfterUnlock` when `shouldShowCloudAuthGate(snap, false)` re-arms while keeping `key={accountId ?? "anon"}` so `inviteSuccess` survives tier upgrade; fix-forward note to also clear `inviteSuccess`/`redeemedTier` on Continue) |
| **P2-ONB-03** | P1/P3 | `apps/web/src/i18n/translations/*/onboardingDiag.json:29`; `docs/user-guides/connecting-computers.md:10-12,24`; `apps/mobile/src/features/connection/*` | Stale `Settings › Machines › Devices` path (actual web path matching `trygoat.ai` is `Settings › Machines › Devices that can connect › Pair a device`, and `ko/onboardingDiag.json:29` leaked English). | **Web & Docs Fixed in Wave 1** (Mobile strings queued for Wave 1B) |
| **P2-ONB-04** | P1 | `pen/internal/daemon/account_join.go:522`; `apps/web/src/auth/CloudAuthGate.tsx:942` | Account with 0 listed machines loops back on "Sign in again" with blunt Pen copy; needs recovery copy / "Start a new fleet" path. | Tracked |
| **P2-PAIR-03** | P3 | `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:418-424` | Specific machine "Add route" does not validate scanned Pen QR `nodeId` against expected machine. | Tracked (Wave 1B Mobile) |
| **P2-PAIR-04** | P3 | `apps/web/src/auth/AccountMeshJoinPanel.tsx:175-184,313-344` | Expired Mesh Join QR hides the QR image but leaves the expired 6-digit verification code and "Enter this code on your phone" prompt visible. | **Fixed in Wave 1** |
| **P2-PAIR-06** | P3 | `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:989-995` | Dismissing/declining a QR approval sheet immediately re-arms the camera scanner on the same QR code. | Tracked (Wave 1B Mobile) |
| **P2-AUTH-06** | P2 | `crates/goat2-engine-sdk/src/pi/probe.rs:305-333` | Unauthenticated Pi shows generic sign-in prompt with no `/login` or API-key guidance. | Tracked |
| **P2-AUTH-07** | P2 | `crates/goat2-engine-cursor/src/probe.rs:140-153,276-292` | Slow `--version` timeout marks Cursor `installed: false` and auto-disables managed instance. | Tracked |
| **P2-AUTH-08** | P2 | `apps/web/src/providers/lock.ts:86-101` | Remote extra provider account handoff blocked by local provider list lookup. | Tracked |
| **P2-AUTH-09** | P2 | `crates/goat2-engine-opencode/src/factory.rs:171-187` | External OpenCode server outage suggests reinstalling local CLI. | Tracked |
| **P2-AUTH-10** | P2 | `crates/goat2-engine-cursor/src/probe.rs:304-315,340-355` | Explicit CLI `Not logged in` overridden as `Authenticated` whenever a key is present. | Tracked |
| **P2-I18N-01..10** | P4 | `OnboardingHomeChoice.tsx:96-135` (macOS "menu bar" on Win/Linux); `desktopText.ts:14-16` ("this Mac" fallback); `BoardOverview.tsx:201` (empty outcome click needs 2 clicks); `setupChecklist.css:27` (hardcoded shadow); mixed Korean politeness (`~습니다` vs `~해요`) in `onboarding.j3.*`; `BotTimelineOverlay.tsx:42-44` English `aria-label` selectors | Polish items documented for post-release / i18n wave. | Tracked |

---

## 3. Verification & Proof Log

### RED → GREEN Reproduction & Targeted Suites
- **Web RED → GREEN:**
  - `pnpm --filter @goat2/web exec vitest run src/auth/CloudAuthGate.test.tsx src/auth/AccountMeshJoinPanel.test.tsx src/providers/defaultSelection.test.ts src/newThreadDraft.test.ts src/providers/ProviderDetail.remoteAuth.test.tsx` → **6/6 test files, 58/58 tests passed** (includes `unit` and `unit-compiled` projects for `AccountMeshJoinPanel.test.tsx`).
  - Broader auth/providers/onboarding unit sweep (`src/auth/`, `src/providers/`, `src/onboarding/`, `ModelPickerNoProviders.test.tsx`, `ProviderDetail.grokDualAuth.test.tsx`) → **all passed** (143/143 + 8/8).
  - Playwright E2E: `e2e/auth-gate-google-tap.spec.ts` (**4/4 passed**), `e2e/welcome-popup.spec.ts` + `e2e/onboarding-o1-pitfalls.spec.ts` (**15/15 passed**).
  - Light & Dark Chromium visual proof captured and inspected for the waitlisted `CloudAuthGate` escape-hatch footer (`Start on this computer` quiet button, monochrome CTA, hairline divider, WCAG AA+ contrast in both themes); uploaded to PR via `scripts/pr-evidence-upload.sh`.
- **Rust RED → GREEN:**
  - `goat2-host-ws` `join_qr_refresh_preserves_desktop_request_id_and_returns_rotated_qr_request_id` failed RED (`left: "qr_req_rotated_2", right: "desk_req_original"`), then passed GREEN: `cargo test --locked -p goat2-host-ws --lib account_http::pending_http::tests` → **6/6 passed**.
  - `cargo test --locked -p goat2-engine-cursor` → **all unit (48/48), integration (`acp` 21/21, `screen_identity` 4/4, `stored_sign_in` 3/3, `subagents` 1/1, `unified_grok` 4/4), and doc tests passed**, followed by `cargo test --locked -p goat2-engine-cursor --lib auth::tests` (**9/9 passed**, with valid v1 `stored_sign_in` fixture + grandchild PID reap verification).
  - `cargo test --locked -p goat2-host-engines --lib auth` → **10/10 passed** (including `barrier_tests`).
  - `cargo test --locked -p goat2-host --test core_behaviour provider_auth_barrier` → **4/4 passed**, including end-to-end `a_cursor_browser_account_switch_recycles_live_sessions_before_next_turn` proving Account A's warm ACP session is recycled before Account B's follow-up turn on the same thread.
- **Static & Hygiene Gates (all exited 0):**
  - `cargo fmt --check`
  - `cargo clippy --locked -p goat2-engine-cursor -p goat2-host-engines -p goat2-host-ws --all-targets -- -D warnings`
  - `pnpm --filter @goat2/web typecheck`
  - `pnpm check:ratchets` (`file-lines-over-1000: 0 / 0`, all ratchets pass)
  - `pnpm check:i18n` (9 locales, 11,394 keys, 0 missing, 0 hard-coded UI text)
  - `pnpm check:frontend`
  - `pnpm lint:oxlint` on all 7 modified TS source files (0 warnings, 0 errors)
  - `python3 scripts/check-layers.py --manifests` (67 crates, 0 violations)
  - `node apps/web/scripts/check-web-flat.mjs`
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` → `0`

### Independent Review & Discipline Gate
- **Round 1 (`gpt-6.3-astra`, `high/default`, reviewed `f217c54146d`):** `P0: 0 | P1: 1 | P2: 6 | P3: 3` — caught that Cursor `Change account` cleared `stored_sign_in` on disk without recycling already-live Cursor ACP processes (`recycles_sessions_on_auth_change` only matched Antigravity), plus 6 P2 edge cases (`Workspace` tier key wiping `inviteSuccess`, silent `503→404/500` leaving `loading`, `refreshCloudMeshJoinQr` missing `accountEpoch`/requestId guard, installing provider bypassing `isStartableProviderEntry`, authenticated async auth failure hiding alternatives, and grandchild PID reap proof) and 3 P3 test/doc polishes. All 1 P1 + 6 P2 + 3 P3 resolved in Round 2.
- **Round 2 (`gpt-6.3-astra`, `high/default`, reviewed `767d3137cd3`):** **APPROVE** (`P0: 0 | P1: 0 | P2: 3 | P3: 2`). Fix-forward P2/P3 follow-ups logged: (1) clear `inviteSuccess`/`redeemedTier` on `Continue` in `CloudAuthGate.tsx` in case the same account later re-arms waitlist/`pending_approval`, (2) also guard the `catch` branch of `refreshCloudMeshJoinQr` by `initialRequestId` alongside `accountEpoch`, (3) run 50× CPU-load flake proof on a non-daily lane host for `verify_status_times_out_when_grandchild_holds_stdout_open` (or separate child readiness before arming the verify clock), and (4) tighten `connecting-computers.md` invite-vs-SAS phrasing & test 503→404 directly in `CloudAuthGate.test.tsx`.
- **Discipline gate:** `node scripts/check-discipline.ts de5ec10b87c869a47bafe06c7725a2497289ba5c 767d3137cd31ad76561b2842aafc7ecd81b89c38` → `0 finding(s)`.

### NOT RUN
- `NOT RUN:` Whole-workspace `cargo test --workspace` and `ci:*` GitHub workflows (`20261215.2` freeze active; targeted changed-crate tests + Clippy + Web/ratchet/i18n/Playwright gates run locally).
- `NOT RUN:` `apps/mobile` simulator/emulator builds and tests (zero edits under `apps/mobile/`; `GOAT Dev iPhone` and `iPhone 17e` were booted by another active lane on this host; Mobile P1s `P1-PAIR-02`, `P1-I18N-01`, `P1-I18N-02` queued for dedicated Wave 1B Mobile lane).
- `NOT RUN:` Real iOS/Android physical devices, live OAuth sign-in against external Google/GitHub/Cursor servers, Windows real-host launch, solo Pen-stopped Auto Hub runtime boot test (residual risk tracked in `P2-ONB-01`).
