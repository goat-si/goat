# Local-vs-Remote Control Parity Audit & Fixes (`2026-12-10`)

- **Base commit:** `3aaaf1a367f` (`origin/goat2`)
- **Branch:** `goat2_local-remote-parity-audit-fixes`
- **Work Class:** `C3` (cross-boundary parity across `@goat2/contracts-rs`, `@goat2/client`, `apps/web`, `crates/goat2-contracts`, `crates/goat2-host-ws`, `crates/goat2-host-peer`, `crates/goat2-host-device`; zero net lines added to `crates/goat2-host-core/src/`)
- **Strict Non-Overlap Exclusions:** `RemoteBrowserLiveView.tsx`, `Goat2BrowserHost.tsx`, `apps/desktop/src/browser/Input.ts`, `apps/browser-helper/`, `crates/goat2-engine-acp/`, `packages/v1/`, `apps/mobile/`, `apps/engine-helper/`, `apps/speech-helper/`.

## 4-Layer Vertical Wiring Plan

| Layer | Scope & Ownership |
|---|---|
| **1. Core / Pure Logic** | `@goat2/client` (`commandDispatch.ts`, `frameRouter.ts`, `terminalLifecycle.ts`, `hostClient/*`), `crates/goat2-host-peer` (`rpc.rs` `artifact_set_pinned`), `crates/goat2-host-device` (`phone_relay.rs` `note_human_device_input`), `crates/goat2-host-ws` (`remote_panel/stream.rs`, `remote_panel/stream/panel_stream.rs`, `peer/panel.rs`, `peer/panel_stream.rs`) |
| **2. Contracts** | `crates/goat2-contracts` (`HostFrame::LiveViewControlChanged` optional `machine: Option<MachineRef>` + regenerated TS/schema), `packages/contracts-rs/src/remoteThreadOps.ts` (`mcp_app_request` owner-routed via `remoteProjects`) |
| **3. UI / Client Surfaces** | Terminal & Mux (`threadTerminals.ts`, `state/terminal.ts`, `MuxStage.tsx`, `useMainComposerBridge.tsx`, `projectScripts.tsx`, `useThreadMux.tsx`, `useMuxTerminals.tsx`); CUA & Phone Live View (`PreviewSessionPicture.tsx`, `PreviewSessionStack.tsx`, `desktopHolds.ts`, `V1DeviceTab.tsx`, `RemoteDeviceView.tsx`, `FleetDevicesTab.tsx`); Settings & Bot Inspector (`GlobalInstructionsCard.tsx`, `NotificationsPage.tsx`, `notifications/prefs.ts`, `Workspace.tsx`, `BotInspector.tsx`, `BotLibrary.tsx`, `BotsChannelsSettingsPage.tsx`, `SecuritySystemSettingsPage.tsx`, `ComputerUseAllowedAppsCard.tsx`, `ComputerUseSettingsPage.tsx`, `MemorySettingsPage.tsx`, `ProviderDetail.tsx`, `AgentDetail.tsx`); Files / Branch / Workspace (`branchDelete.tsx`, `V1ThreadDetailsPopover.tsx`, `ChatMarkdown.tsx`, `chatMarkdownFileLinks.ts`, `v1ShortcutsDispatch.ts`, `DiffPanel.tsx`, `BotChat.tsx`, `threadMenu.ts`, `V1GitActionsControl.tsx`, `useComposerSkillSources.ts`, `ProjectsGitSettingsPage.tsx`, `AddProjectCard.tsx`) |
| **4. Verification & Hygiene** | RED-first Vitest & Rust unit tests for every parity fix; 9-locale `pnpm check:i18n`; `pnpm -r typecheck`; `pnpm check:ratchets`; `python3 scripts/v1-lift.py --check`; `node scripts/check-discipline.ts origin/goat2 HEAD`; `cargo fmt`/`clippy -D warnings`/`cargo test` on touched crates; multi-round `gemini-4-neon` (`high`) review until 0 P0/P1. |

## Consolidated Local-vs-Remote Parity Audit Matrix

### Cycle 1 — Remote Terminal & Multiplexer (P0/P1/P2)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| T-1 | **P0** | Cross-machine `t1` terminal ID collision: `resolveTerminalScope` falls through on explicit local scopes to remote watches; `terminalScopes`/`terminalInput`/`resizeTerminal`/`terminalErrorNotice` keyed by bare `terminalId` | `packages/goat2-client/src/commandDispatch.ts`, `hostClient/{state,commands,workspace,frames}.ts` | Planned |
| T-2 | **P0** | Cold-start / reload race: `ThreadTerminals.start()` fires remote `terminal_list` before `host_status` delivers `remotePanels: true`, sticking restored remote panes on `remote_outdated` | `apps/web/src/v1/seam/state/threadTerminals.ts`, `packages/goat2-client/src/hostClient/core.ts` | Planned |
| T-3 | **P1** | Pen 2 stream drop (`remote_unreachable`) strands pane in `exited_error` with no auto-reconnect; `MuxStage` unmounts offline terminal pane destroying frozen scrollback | `apps/web/src/v1/seam/state/terminal.ts`, `packages/goat2-client/src/terminalLifecycle.ts`, `apps/web/src/mux/MuxStage.tsx` | Planned |
| T-4 | **P1** | `useMainComposerBridge` publishes under raw `card.id` instead of `threadKey`, breaking terminal "Add to chat" & drawer-close focus restore on all remote threads | `apps/web/src/threads/thread-mode/useMainComposerBridge.tsx` (+ callers) | Planned |
| T-5 | **P1** | `!card.machine` guard in `useThreadTerminalCwd` blocks remote project-root terminals; remote split after `cd` outside workspace fails instead of falling back to thread root; `onRestart` unwired from `client.terminalRestart`; misplaced `preview_subs` cap check on `SubscribeTerminal` | `apps/web/src/v1/seam/goat2/terminal/projectScripts.tsx`, `useThreadMux.tsx`, `useMuxTerminals.tsx`, `crates/goat2-host-ws/src/ws/peer/panel_stream.rs` | Planned |
| T-6 | **P1** | Sending-host remote terminal input queue drops chunks without stop-on-overflow latch (`INPUT_OVERFLOW`) and drops `Resize`; peer gate suppresses `Resize` on overflow | `crates/goat2-host-ws/src/ws/remote_panel/stream.rs`, `crates/goat2-host-ws/src/ws/peer/panel.rs` | Planned |

### Cycle 2 — Remote Desktop CUA & Phone Live View / Take Control (P0/P1/P2)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| C-1 | **P0** | `LiveViewControlState.threadId` returned/pushed raw without `machine`, while web UI stores/looks up by machine-scoped `threadKey` -> remote desktop Take Control & Input completely broken | `crates/goat2-contracts/src/subscribe/host_frame_vcs_runtime.rs`, `crates/goat2-host-ws/src/ws/remote_panel/stream/panel_stream.rs`, `packages/goat2-client/src/{frameRouter.ts,hostClient/watches.ts}` | Planned |
| C-2 | **P1** | Card-level "Take over" `!card.machine` guard forces remote machine-wide hard stop instead of SOFT_PAUSE; remote card never enters paused/Resume; "Resume" calls local host | `apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionStack.tsx`, `desktopHolds.ts` | Planned |
| C-3 | **P1/P2** | `PreviewSessionPicture`: omits `machine` on `liveTarget`, skips `liveFrame.viewportWidth` fallback, floods 64-slot Pen 2 queue on desktop `pointermove`, lacks `onPaste`/IME `Text` + `onContextMenu` preventDefault + error surfacing | `apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionPicture.tsx` | Planned |
| P-1 | **P0** | `RemoteDeviceView` status-only despite Pen 2 `phoneFrame`/`phoneInput` relay already built; `V1DeviceTab` passes scoped `threadKey` instead of raw `threadId` (breaking session matching); `phone_relay.rs` never calls `note_human_device_input` (remote human taps race active agents) | `apps/web/src/v1/seam/goat2/device/{V1DeviceTab.tsx,RemoteDeviceView.tsx}`, `crates/goat2-host-device/src/device/phone_relay.rs` | Planned |

### Cycle 3 — Silent Wrong-Machine Settings & Remote Bot Inspector (P0/P1/P2)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| S-1 | **P0** | `GlobalInstructionsCard` ignores `useSettingsMachineScope()` and silently reads/overwrites LOCAL `MEMORY.md` under remote scope | `apps/web/src/settings/general/GlobalInstructionsCard.tsx` | Planned |
| S-2 | **P0** | `NotificationsSettingsMain` / `notifications/prefs.ts` ignore `useSettingsMachineScope()` and silently mutate LOCAL host notification settings | `apps/web/src/settings/NotificationsPage.tsx`, `apps/web/src/notifications/prefs.ts` | Planned |
| S-3 | **P0** | Remote `BotInspector` drops `scopeMachine` on Settings navigation (opening LOCAL main bot!), passes bare `bot.threadId` to `BotLibrary`, which hardcodes `LOCAL_ONLY = [null]` | `apps/web/src/app/Workspace.tsx`, `apps/web/src/bot-home/{BotInspector.tsx,BotLibrary.tsx}` | Planned |
| S-4 | **P0** | `ProjectsGitSettingsPage` + `AddProjectCard` ignore `useSettingsMachineScope()` and silently list/browse/add LOCAL projects while `SettingsScopeSentence` on the same page selects a remote machine | `apps/web/src/settings/ProjectsGitSettingsPage.tsx`, `apps/web/src/settings/projects/AddProjectCard.tsx` | Planned |
| S-5 | **P1** | `BotsChannelsSettingsPage` and `SecuritySystemSettingsPage` never mount `<SettingsScopeSentence />`; remote main bot lookup uses bare `sessionThreadId` and leaks local `useWelcomeBotModel` | `apps/web/src/settings/{BotsChannelsSettingsPage.tsx,SecuritySystemSettingsPage.tsx}` | Planned |
| S-6 | **P1/P2** | Broken "Open thread" links on remote scope (`ComputerUseAllowedAppsCard`, `MemorySettingsPage`); `AgentDetail` CUA settings link omits `scopeMachine`; `ComputerUseSettingsPage` `!remoteTarget` edge case; `ProviderDetail` hardcodes "This Mac" | `apps/web/src/settings/{ComputerUseAllowedAppsCard.tsx,ComputerUseSettingsPage.tsx,MemorySettingsPage.tsx}`, `apps/web/src/agents/AgentDetail.tsx`, `apps/web/src/providers/ProviderDetail.tsx` | Planned |

### Cycle 4 — Files, Branch, Workspace, MCP Apps & Protocol Fixes (P1/P2)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| F-1 | **P1** | Command Palette "Delete branch…" omits `threadId` in `listGoat2Refs` (lists LOCAL branches, deletes on REMOTE machine!) | `apps/web/src/v1/seam/goat2/palette/branchDelete.tsx` | Planned |
| F-2 | **P1** | `V1ThreadDetailsPopover` hard-hides `BranchToolbar` (`!card.machine`) despite Pen 2 branch ops being `OWNER` | `apps/web/src/v1/seam/goat2/details/V1ThreadDetailsPopover.tsx` | Planned |
| F-3 | **P1** | `ChatMarkdown` file-link basename lookup omits `threadId`/`machine` and hits LOCAL host | `apps/web/src/v1/components/ChatMarkdown.tsx`, `apps/web/src/v1/seam/components/chatMarkdownFileLinks.ts` | Planned |
| F-4 | **P1** | Unguarded local Electron `openInEditor`/`revealInFinder` on remote paths (`v1ShortcutsDispatch`, `ChatMarkdown`, `DiffPanel`) | `apps/web/src/ui-state/v1ShortcutsDispatch.ts`, `apps/web/src/v1/components/{ChatMarkdown.tsx,DiffPanel.tsx}` | Planned |
| F-5 | **P1** | `BotChat.tsx` passes remote `providerCwd` to local `useV1ProviderCommands`; `useComposerSkillSources` skips remote global skills on new remote threads | `apps/web/src/app/BotChat.tsx`, `apps/web/src/v1/seam/goat2/composer/useComposerSkillSources.ts` | Planned |
| F-6 | **P1** | Sidebar "Find in thread" dispatches bare `card.id` instead of `threadKey(card.id, card.machine)` | `apps/web/src/v1/seam/goat2/sidebar/threadMenu.ts` | Planned |
| F-7 | **P1** | Stale client-side block on `mcp_app_request` (`remoteThreadOps.ts`) despite Pen 2 relay & integration test already landed | `packages/contracts-rs/src/remoteThreadOps.ts` | Planned |
| F-8 | **P1** | `artifact_set_pinned` forwarded by `thread_commands.rs:71` but omitted from `deserialize_ui_thread_control` in `rpc.rs:811-852` | `crates/goat2-host-peer/src/rpc.rs` | Planned |
| F-9 | **P2** | `V1GitActionsControl` hides/drops PR base branch picker on remote non-fork repos despite Pen 2 forwarding | `apps/web/src/v1/seam/goat2/forge/V1GitActionsControl.tsx` | Planned |

### Tracked Follow-Ups (Require New Host/Pen 2 RPC Surfaces — Out of Scope for Zero-`host-core` Growth PR)
- New remote thread `start_thread` with attachments & `contextRecords` (`UiStartRequest` + staged draft forwarding in `goat2-host-core`).
- Remote HTML artifact `goat.storage` persistence bridge over Pen 2.
- Remote `update_project` / `delete_project` / `clone_project` / `cancel_project_clone` over Pen 2 (`UiProjects`) + unlocking remote project scripts CRUD & "Project settings" context menu.
- Remote `list_delete_receipts` / `restore_deleted_thread` / `purge_delete_receipt` (Archived & Recently Deleted Undo across machines).
- Remote Routines / Schedules UI (`list/create/update/delete/run_scheduled_task` over `UiSettings`), Pulls Mode remote host filter, Storage worktree inventory & disk breakdown, Usage tokens/cost ledger, Remote HTTP MCP OAuth, Remote thread history search (`search_threads`), Remote physical Android input + Korean/IME `PhoneRelayInput::Text` + device lifecycle RPCs, and Host MCP catalog `hostRoutable` expansion.

## Progress & Verification Log
- `2026-12-10`: Completed 4-domain parallel read-only audit + baseline `pnpm check:ratchets` (all green; `host-core-src-lines: 152076/152090`, `react-effect-hooks: 141/141`, `manual-memo-hooks: 37/37`). Entering Cycle 1 (Build).
