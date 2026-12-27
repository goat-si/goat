# 2026-12-26 — VULN-6 Electron Desktop Security Fixes (P1-3, P1-4, P2-8)

- **Base**: `origin/goat2` @ `178047d8e1f692f29ae49391674d4ee6a939891a`
- **Class**: C4 (Security / Auth / Permissions)
- **Scope invariant**: `apps/desktop/src/main.ts` was left 100% untouched (0 diff lines).

## Summary of Changes

1. **[P1-3] Explicit app-window permission allowlist & device-permission block**
   - Converted `apps/desktop/src/security/appWindowPermissions.ts` into a fail-closed boot-chunk registry (`registerAppWindowPermissionsInstaller` + `denyCameraInAppWindows`) so `apps/desktop/src/main.ts` stays untouched and the boot chunk stays under its 200,000-byte budget.
   - Added `apps/desktop/src/security/appWindowPermissionsPolicy.ts` (exported via `apps/desktop/src/mainSubsystems.ts`, registered in `apps/desktop/src/mainSubsystemInstall.ts` during `buildEarlyDesktopSubsystems` using `deps.isAppUrl` before `denyCameraInAppWindows(session.defaultSession)` runs).
   - Replaced the camera-only denylist with an explicit allowlist (`display-capture`, `clipboard-read`, `clipboard-sanitized-write`, `fullscreen`, `local-fonts`, `loopback-network`, `notifications`, plus audio-only/empty-mediaTypes `media`) gated on `details.isMainFrame === true` and verified credential-free app URLs (`contents.getURL()`, `requestingUrl`, `securityOrigin`, `requestingOrigin`, and non-empty `embeddingOrigin`).
   - Blocked hardware device permissions via `session.setDevicePermissionHandler(() => false)` and canceled `select-hid-device`, `select-usb-device`, and 4-arg `select-serial-port` session pickers.

2. **[P1-4] Deep-link OAuth gate hardening**
   - Removed the `{ kind: "app" }` fallthrough and `DesktopAppDeepLink` from `apps/desktop/src/app/deepLinks.ts` (`classifyIncomingDeepLink`), closing the bypass where `/settings/channels#state=...&channel_oauth=...` skipped `evaluateAuthCallbackGate`.
   - Added `apps/desktop/src/app/oauthStartUrl.ts` (`isVerifiedOAuthStartUrl`, lazy chunk via `mainSubsystems.ts`): strict HTTPS allowlist for verified GOAT account/channel OAuth-start endpoints with canonical raw pathname enforcement, single clean `state`, and single exact `channels.trygoat.ai` `redirect_uri` for Slack/Discord.
   - Hardened `apps/desktop/src/app/oauthCallbackGate.ts`: `isExactAppOrigin` rejects credentials, control chars/whitespace, and sandbox shell paths; `createAuthFlowActivationTracker` uses nullable expiry (fixing `now() === 0`), stores `armedSenderUrl`, and consumes single-use via `consumeActivation()`.
   - Updated `apps/desktop/src/mainIpcHandlers.ts`: `openExternalIpc` captures `senderFrameUrl` synchronously before awaiting `openExternalIfSafe` and arms activation ONLY when `isVerifiedOAuthStartUrl(url)` is true (never clobbering an active arming on unrelated links); `openIncomingUrl` fails closed on `oauth_callback` when absent/unloaded unless activation was genuinely armed, and guards `!win.webContents.isDestroyed()`.

3. **[P2-8] Clean `window.open` denial & desktop main-frame IPC migration**
   - Removed the dead `isTrustedMainFrameWindowOpen` guard and `details as never` casts from `apps/desktop/src/window/subframeNavigationPolicy.ts` and `apps/desktop/src/window/threadPopouts.ts` (preserving `isTrustedMainFrame` for `guestContextMenu.ts`); both main windows and thread popouts now unconditionally return `{ action: "deny" }` without calling `openExternalIfSafe`.
   - Migrated legitimate desktop main-frame opens in `apps/web` to authenticated `window.goat2Desktop.openExternal` IPC: `apps/web/src/desktop/externalAnchorLinks.ts` (wired in `apps/web/src/main.tsx`), `apps/web/src/providers/providerInstance.ts`, `apps/web/src/slot-features/mcp-app/McpAppFrame.tsx`, and `apps/web/src/remoteOpen.ts` (`http:`/`https:`).

## Audits & Verification

- **Research leaves (Phase P)**: 2 parallel read-only leaves (`gemini-4-neon`, high) audited Electron 45.7.0 types, permission usage, OAuth start/callback flows, and desktop `window.open` callers.
- **Plan Audit (Phase A)**: Round 1 flagged 2 P0 / 4 P1 (66-byte boot chunk headroom, desktop `<a target="_blank">` migration, `local-fonts`/`loopback-network`, fail-closed checks, HPP `redirect_uri`, `isExactAppOrigin` hardening); Round 2 **PASS (0 P0 / 0 P1)**.
- **Red -> Green proof**: 13/29 RED failures across P1-3, P1-4, and P2-8 before production edits -> all GREEN after fixes.
- **C-Gate Code Review (Phase C)**: Round 1 caught a P1 via live Electron 45.7.0 probe (`details.embeddingOrigin` is populated with top-level app origin on main-frame permission checks) + P2/P3; fixed and re-verified in Round 2 **PASS (0 P0 / 0 P1)**.
- **Fresh checks**:
  - Targeted desktop suite (14 test files incl. `bootBundle.test.ts`, `startupImportGraph.test.ts`, `ipcChannels.test.ts`, `mainIpcHandlers.oauth.test.ts`, `appWindowPermissions.test.ts`, `deepLinks.test.ts`, `oauthCallbackGate.test.ts`, `oauthStartUrl.test.ts`, `rendererNavigation.test.ts`, `attachMainWindow.test.ts`, `threadPopouts.test.ts`, `guestContextMenu.test.ts`, `fullscreenExit.test.ts`): **79/79 PASS** (`BOOT_BYTES: 199,030 / 200,000`, pure ASCII).
  - `pnpm --filter @goat2/desktop typecheck`: **PASS** (exit 0).
  - `pnpm --filter @goat2/web exec vitest run src/desktop/externalAnchorLinks.test.ts src/slot-features/mcp-app/McpAppFrame.test.tsx`: **9/9 PASS**.
  - `pnpm --filter @goat2/web typecheck`: **PASS** (exit 0).
  - `node scripts/check-regex-linear.ts`: **PASS** (0 open).
  - `git diff --name-only apps/desktop/src/main.ts`: empty (untouched).
  - `NOT RUN:` Full `pnpm --filter @goat2/desktop test` across unrelated desktop suites and full `apps/web` Vitest suite (scoped to all affected desktop/web suites + full desktop/web typechecks).
