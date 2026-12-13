# 2026-12-13 — PRD Part 6: GenUI Interactive Cards & Desktop Polish

Base commit: `f5ffafa725` (`origin/goat2`)
Branch: `goat/eeeee914`
Scope: `crates/goat2-contracts`, `packages/contracts-rs`, `packages/goat2-client`, `apps/desktop`, `apps/web`
Hard invariants preserved:
- `crates/goat2-host-core/src/`: `0` net production lines touched.
- Forge atomic staging and skill approval CAS untouched.
- Zero `useEffect`/`useLayoutEffect` hooks added in `apps/web`; zero manual memo hooks; zero native `title=` attributes.

## Decisions & Plan Audit (Dual A-Gate Resolved)

Two independent A-Gate reviews (`antigravity / gemini-4-neon`) audited the Phase P plan across security, contracts, ratchets, UX, wiring, and test compatibility before Phase B began. All P0/P1 blockers were resolved up front:

1. **GenUI Interactive Card Protocol (22 node types, 5 state bindings, 8 typed intents):**
   - Defined closed Rust contracts in `crates/goat2-contracts/src/genui.rs` (`GenUiCardSpec`, `GenUiNode`, `GenUiStateBinding`, `GenUiIntent`) with strict zero-egress/CSP/bound validation (`validate_genui_card`, `validate_genui_relative_path`), registered in `codegen.rs` (`ROOTS` 330 -> 334) and `packages/contracts-rs/`. Added canonical schema fixtures and roundtrip decoders.
   - Mirrored identical zero-egress, CSP, prototype-pollution (`Object.create(null)` + forbidden identifier checks), bounded template interpolation, and declarative cycle-free binding/intent evaluation in `@goat2/client` Zone A (`packages/goat2-client/src/genui/`).
   - Built pure L3 renderer (`apps/web/src/features/genui/`) with DI `copy` props and zero L4 imports, hosted by L4 adapter (`apps/web/src/genui/GenUiCardHost.tsx`) wired into `ChatMarkdown.tsx` for ```` ```genui ```` and ```` ```interactive-card ```` fences, plus `botChatText.ts` / `BotTimelineOverlay.tsx` / `botChatPolish.css` so bot bubbles never fold interactive cards.
   - `run_command_proposal` never executes shell commands directly (emits explicit user-confirmed proposal text); `open_file` accepts strictly validated workspace-relative paths gated by `fileActions !== false && threadRef !== undefined && canOperateHost`.

2. **Desktop Polish (7 vertical slices):**
   - **`ENOSPC` Disk-Full Graceful Fallback:** Added `apps/desktop/src/app/enospcFallback.ts` (`isDiskFullError`, `writeFileAtomicGraceful` with `.tmp` cleanup and rate-limited logging) wired into `DesktopAppSettings.ts` and `snapShot/shortcut.ts`.
   - **`H-41` Reconnect Banner + `disk-full` Banner:** Added `reconnectNow?()` to `packages/goat2-client/src/hostClient/{platform,connection}.ts` (0 lines added to frozen `apps/web/src/host/client*`), `WebSocketTransport`, and `SwitchableTransport`. Extended `StatusBanners.tsx` with attempt/disconnect count details, 1-click `Reconnect now` and `Open Storage` buttons (rendered only when handlers are supplied so existing non-action assertions hold), wired in `ThreadColumn.tsx`, `BotChat.tsx`, and `Workspace.tsx` (`WorkspaceStatusBannerFallback`).
   - **Electron OS Tiling Stage Mode:** Added `apps/desktop/src/window/stageModeTiling.ts` (4 closed presets: `split-left`, `split-right`, `focus-stage`, `restore`; fullscreen guard; min-size clamp; `closed` cleanup; zero focus-stealing APIs), wired lazily via `mainSubsystems.ts`, `mainIpcHandlers.ts`, `ipcChannels.ts`, `preload.cts`, `StageViewport.tsx`, and `StageModeHost.tsx` (with React 19 ref-cleanup auto-restore on unmount/exit).
   - **`certTrust` Management & Atomic Persistence:** Added `listCertificateApprovals`, `revokeCertificateApproval`, `revokeAllCertificateApprovals`, and atomic `.tmp` + rename persistence with ENOSPC cleanup in `BrowserSession.ts`; wired 3 `PREVIEW_CERT_TRUST_*` channels through `preview/{channels,previewContracts,ipc}.ts` and `preload.cts`; added `CertTrustSettingsCard.tsx` under local Settings > Security & System > Secrets (`#certificates`).
   - **Tray Thread Hub:** Extended `trayMenuPayload.ts`, `trayMenu.ts`, `desktopText.ts`, and `trayMenuFeed.ts` with validated optional `status` (`running` / `needs_you` / `idle`), `machine`, allowlisted `threadProjectLabel` project names, and a `Running threads` hub section ahead of `Recent threads`.
   - **macOS `Point and Ask`:** Implemented monochrome `SnapShotAttachmentDetails.tsx` (app/window metadata + copy action) and `snapShotPaletteItems.tsx` (`search.palette.pointAndAsk`) while preserving `ComposerSnapShotAction.tsx`'s privacy invariant (composer click never captures GOAT's own window).
   - **`Cmd+K` Inline Diff:** Added `diffPaletteItems.tsx` (`search.palette.openInlineDiff`) and `Cmd+K` capture in `AnnotatableCodeView.tsx` that opens an inline comment/ask draft only when diff lines are selected (never stealing global `Cmd+K` Command Palette otherwise).

3. **i18n & Preload Budget:**
   - Added all new keys across all 9 locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`), including lazy `genui` catalog group (`apps/web/src/i18n/groups/genui.ts`).
   - Kept `preload.cts` self-contained with zero value imports (950 lines <= 1000) and `main.ts` at 997 lines (<= 1000), preserving CJS VM tests and the 200 KB ASCII boot bundle budget.

## Dual C-Gate Review Resolution

Two independent C-Gate reviewers (`antigravity / gemini-4-neon`) audited commit `3ea3000c77` and surfaced 1 P0 and 8 P1 findings (plus layout polish P2). All were fixed and covered by new tests:
- Split `crates/goat2-contracts/src/genui.rs` into `crates/goat2-contracts/src/genui/{mod.rs,validate.rs,tests.rs}` (538 / 686 / 342 lines, keeping `rust-file-lines-over-1000` at `133 / 134`).
- Enforced `1..=1_000_000` on `GenUiIntent::OpenFile.line` in Rust, accepted `null` optional fields in TS `validate.ts` (matching Rust serde & JSON Schema), and refined protocol-relative URL checks in both Rust and TS so `//` code comments pass while `//evil.example/...` remains blocked.
- Disabled GenUI inline `code` Copy button while streaming (`isFinal === false`), wired `LiveVisualFollowUpContext` in `GenUiCardHost.tsx` and `onVisualFollowUp` in `ThreadColumn.tsx`, and gated `"Action sent"` / `"openFileUnavailable"` feedback on actual handler dispatch.
- Wired live `host_status.disk.level === "critical"` (`useHostDiskCritical` via `useSyncExternalStore`) into `ThreadColumn`, `BotChat`, and `WorkspaceStatusBannerFallback` (using a non-layout-pushing fixed overlay in non-hosted mode).
- Implemented real clipboard copy in `apps/web/src/components/chat/copySnapshot.ts` and rendered `SnapShotAttachmentDetails` on all `snap-shot` attachments.
- Fixed `StageModeHost.tsx` to hydrate `getStageModeTilingState()`, keep `cursorSubscriptionRef(client)` reactive across `client` changes, and use a dedicated unmount-only ref with per-pane `ownedTilingRef` (zero spurious restores, double-restores, or split-pane clobbering).

## Verification Log

- `cargo test -p goat2-contracts --lib genui::tests`: PASS (4/4)
- `cargo test -p goat2-contracts --test generated --test roundtrip`: PASS (6/6 generated, 45/45 roundtrip across 334 roots)
- `cargo clippy -p goat2-contracts --all-targets -- -D warnings` & `cargo fmt --check`: PASS
- `pnpm -r --workspace-concurrency 4 typecheck`: PASS (0 errors)
- `pnpm check:ratchets`: PASS (all ratchets & unwired seam audits green; `rust-file-lines-over-1000: 133/134`, `file-lines-over-1000: 0/0`, `react-compiler-bailouts: 0/0`)
- `pnpm check:i18n`: PASS (9 locales, 10,498 keys, 0 missing, 0 hardcoded UI strings)
- `python3 scripts/check-frontend-layers.py`: PASS (0 new violations)
- `pnpm lint:oxlint`: PASS (0 errors across 11,999 files)
- `pnpm --filter @goat2/client test`: PASS (250/250 test files, incl. 6/6 `genui.test.ts`)
- `apps/desktop` & `apps/web` unit tests: PASS (all touched suites green)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- `NOT RUN:` Full Rust workspace suite (`cargo test --workspace`) and mobile simulator builds (no changes under `apps/mobile/` or `crates/goat2-host-core/`).
