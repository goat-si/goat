# 2026-12-19 · Native iOS Settings hub (lane s9)

Lane s9 owns Settings in `apps/mobile-ios`: `Features/SettingsSuite`, `Settings`, `Notifications`, `Diagnostics`, `FleetControl`, `Machines`, `Usage` and their tests. Base `origin/goat2_native_ios_trunk` e7a04deceb. Specification: the React Native app at `origin/goat2` 65516bca12 (`apps/mobile/src` is identical in the trunk).

## Decisions
- One hub: the RN list from `features/settings/SettingsRouteScreen.tsx:240-398` under the GOAT 2 visibility rules of `SettingsRouteScreen.logic.ts:56-91` (no Hub devices, GOAT Connect, Server settings or Scheduled tasks; no search on iOS). The 10D root (#6506) and the 10G groups (#6511) are deleted.
- The native client exposes no account, host notification, GOAT Bot home, memory, project, Computer Use or usage calls yet. Rows that need them are hidden until a core lane adds the call. Account is hidden for the same reason; RN shows it on GOAT 2 hosts, so this is one line to flip once the call exists.
- Device preferences live in one JSON document under the UserDefaults key `goat.preferences` with RN field names (`mobile-preferences.ts:35,126-189`), in the new shared folder `Sources/Preferences`. The shell injects it; other features read it from there.
- Navigation leaves this lane as RN route names (`SettingsRouteCatalog`) through closures until the shell lane's `GoatNavigator` lands on the trunk.
- Pull requests: PR1 hub and deletions, PR2 sub-screens (stacked on PR1), PR3 Usage.

## Verification setup
- Until 2026-12-19 08:20 this Mac had Command Line Tools only. A plain `swift build` on the trunk failed with the macOS 27 SDK (SwiftUI `@State` macro plugin missing); the 26.5 SDK compiled everything except `#Preview`.
- Xcode 27.3 is now installed. With `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`, `swift build --build-tests -Xswiftc -warnings-as-errors` completes and `swift test --filter NativeDesignGateTests` passes (2 tests). `xcode-select` still points at the Command Line Tools.
- Shared simulators `GOAT Dev iPhone` (iPhone 17 Pro) and `GOAT Dev iPad` (iPad Pro 13-inch M5) were created on iOS 27.3.

## Status
- Roadmap and audit done (plan audit round 2 PASS).
- NOT RUN: everything below this line is still to do (PR1, PR2, PR3).

## Pass-10 P0: one tap in a Settings row ran every button in it (P10T2-06, P10T2-07, P10T2-10)
- Cause: in a SwiftUI `List`, a row whose buttons use the default style treats the whole cell as one button. A tap anywhere in the row runs every enabled button in it. Connector approvals ran Deny and Approve together, a Channels connection card ran Test ping, Reconnect, Make link code, Unlink and a routing update, the Proactive Bot time row saved when the field was tapped, and the Discord token row cleared the token. The same pattern let a tap on a standing grant, a legacy Slack user, an Account web session or a mesh device name run its Revoke or Unlink.
- Fix: those rows use `.buttonStyle(.borderless)`, so each control keeps its own hit area and a tap on row text runs nothing. RN runs only the pressed control (`MobileBotChannelsParts.tsx:163-449`, `ActiveWebSessionsSection.tsx:335-341`, `MeshDevicesRevokeSection.tsx:202-212`). Rows with one full-width button keep the default style.
- Proof: `SettingsRowButtonIsolationTests` hosts each real row in a `List` on the iOS Simulator, drives its cell as UIKit does for a finger tap (highlight, select, primary action) and records client calls. A trailing one-button sentinel row proves the tap reaches SwiftUI. All 7 tests failed before the fix and pass after it.
- Other Settings pages checked for the same pattern: Machines, Archive and Legal have none (Legal already sets a style). Usage has one non-destructive case (Manage usage shares its row with the label), left for the next regular pull request.
- Follow-up (review P2): the borderless buttons are about 20 pt tall in the connector card, below the 44 pt RN uses. The tests drive the cell and do not touch a control at its coordinates.

## Pass-10 regular rows (stacked on #6689)
- P10T1-07: Settings > Archive titles a group with the Threads lane's `projectLabel` (record title or folder, never a project id) and passes `updatedAt` as the sort time (RN `archivedThreadList.ts:24-27,60-63`). A thread with no project record stays listed under an untitled group so it can still be unarchived; RN draws only threads that have a record.
- P10T2-08: Channels labels as RN ("1 linked account", Copy "{command}", "Open in Telegram", "Add custom bot" / "Update bot token" / "Saving...").
- P10T2-09: already fixed in #6689.
- P10T2-11: the Profile row stays drawn ("GOAT Bot", disabled, value "Couldn't load", "Loading…", "Offline" or "Not started yet"). The purpose line the row cited as missing was already shown.
- P10T2-12: backup rows "{n}. {model}" with "{provider} · Remove" or "{provider} · another provider · Remove" below.
- P10T2-13: Save with nothing changed closes the sheet and clears an earlier photo error; a save that goes through already cleared it (checked: that test passed before the change, so it is not claimed as red).
- #6689 review P2: shared-row actions use `SettingsRowActionButtonStyle` (borderless, label at least 44 pt). Usage "Manage usage" uses it too.

## Settings > Scheduled tasks on GOAT 2 hosts (updated for R16-12, R16-13, R16-14, R16-17)
- Capable GOAT 2 hosts expose `host_status.mobileRoutineCrud` (`SettingsScheduledTasksRouteScreen.tsx:221-231,305-334` at `e9e35007f28` / `5f774cf45e`). Per environment, when `mobileRoutineCrud == true` the native page renders the CRUD list (`+` New task when writable, tappable rows to Edit, overflow menu with Edit / Pause or Resume / Run now / destructive Delete with `"Delete task?"` confirmation, and `"Settings write permission is required on this device."` footer when `!canWrite`); when `mobileRoutineCrud` is `nil` or `false` it fails closed to the operational-routines view (`OperationalRoutinesSection.tsx:40-274`).
- One Settings scope: the hub and every Settings page read one `SettingsScopeStore`. A newly mounted Settings starts from every environment, as RN resets the filter when Settings closes (`settings-environment-filter.tsx:71-90`).
- Entry points belong to other lanes: the command palette row (`CommandPalette.tsx:387-392`), a thread automation message's "Open automation" (`ThreadAutomationMessageRow.tsx:111-118`), and GOAT Bot Home > Routines > `Edit` (`MobileBotRoutines.tsx:98-101`, `GoatBotScreen.tsx:709-720,1042-1049`, lane R16-15). The Settings hub keeps hiding the row on GOAT 2 hosts (`SettingsRouteScreen.logic.ts:84-90`).
- Ported routes: `SettingsScheduledTaskNew` (`settings/scheduled-tasks/new`) and `SettingsScheduledTaskEdit` are ported and registered for GOAT 2 hosts with `mobileRoutineCrud` (`SettingsScheduledTasksRouteScreen.tsx:228-231,245,321,387-392` at `e9e35007f28`; `Stack.tsx:443-451`), including the GOAT 2 fixed-run-context editor (`ScheduledTaskContextSections.tsx:107-153`), changed-fields-only edits (`scheduledTasksMethods.ts:655-678`), unsaved-changes leave guard, read-only webhook schedule view, and once-only webhook signing-secret rotation (`WebhookSecretOnceSheet.tsx:1-37`).
- Stay do-not-port (v1 only): `SettingsScheduledTaskBranch` and `SettingsScheduledTaskModel`. `ScheduledTaskContextSections.tsx:123-153` returns early for `fixedRunContext` on GOAT 2 hosts and never renders Model, thread mode, or Workspace / Base branch pickers.
- Missing live client calls (live-client lane R16-09): `loadScheduledTasks(environmentID:)`, `setScheduledTaskEnabled(environmentID:taskID:enabled:)`, `runScheduledTaskNow(environmentID:taskID:)`, `readHostRoutineCrud(environmentID:)`, `createScheduledTask(environmentID:input:)`, `updateScheduledTask(environmentID:input:)`, `deleteScheduledTask(environmentID:taskID:)`, `rotateScheduledTaskWebhookSecret(environmentID:taskID:)`, reactive `mobileRoutineCrud` / `settings:write` + owner trust grant state, and a live update stream (RN `scheduledTasksLive`). The live client falls through to `GoatCoreScheduledTasksCalling` protocol defaults, which throw `GoatCoreError.coreBindingNotAttached`; `PreviewGoatCoreClient` exposes the full CRUD + rotation demo with `mobileRoutineCrud == true` and `canWrite == true`.

## Settings > Provider accounts (pass 5, PR5c)
- RN hides the hub row on GOAT 2 hosts (`SettingsRouteScreen.logic.ts:71-90`) and the setup checklist step (`MobileSetupChecklistSection.tsx:176-179`), but the route stays reachable from GOAT Bot model setup (`GoatBotScreen.tsx:256`), a human handoff card (`HumanHandoffCard.tsx:258`), Media Studio (`MobileMediaStudioScreen.tsx:180`) and machine detail (`SettingsEnvironmentDetailRouteScreen.tsx:571`). The native route is a registered page that reads the shared Settings scope and draws its menu.
- Ported from `SettingsProviderAccountsRouteScreen.tsx:57-549`, `ClaudeAccountControls.tsx`, `AddClaudeAccount.tsx`, `claude-account-plan.ts`, `provider-accounts-selection.ts` and `CodexHomeRouteStatus.tsx` at origin/goat2 41c96f5e96.
- Entry points owned by other lanes: GOAT Bot model setup passes `environmentId` and `instanceId` (Bots lane), a human handoff card passes `environmentId` with optional `driver` and `instanceId` (Threads lane), and Media Studio opens it without params when it has no providers. Machine detail (this lane) draws its provider list only when the client exposes host config, so its "Open {provider} account sign-in" row waits for that call.
- Missing client calls: `loadProviderAccounts`, `subscribeProviderAccounts`, `subscribeProviderAuth`, `startProviderAuth`, `respondProviderAuth`, `completeProviderAuth`, `cancelProviderAuth`, `logoutProviderAuth`, `removeProviderAuthMethod`, `mutateProviderInstance`, `refreshProviderStatus`.
- Review (Terra xhigh) PASS. Fix forward: an account watcher that fails has no retry; environments load one after another, so one slow machine holds the others; a late sign-in response can clear a newer answer the person is typing.

## OAuth return schemes and device-walk demo data (P12U-02, pass-13 items C and D)
- Connector sign-in, the connector return URL and Slack/Discord channel sign-in check `GoatDeepLink.acceptsScheme(_:)`, the schemes this build registers, instead of RN's scheme names. Preview (`goat2-native`) and Dev (`goat2-native-dev`) now offer connector, Slack and Discord sign-in.
- Connector sign-in needs a host with goat2 #6717. The client cannot tell an older host, so the button shows and the host's refusal message is shown, or "Request failed." when it sends none (RN `useMobileConnectors.ts:358-376`).
- The channels bridge accepts the native schemes since its redeploy from goat2 d5287d171323, so Slack and Discord follow the scheme check alone. Telegram links by code and needs no return URL.
- GOAT Cloud account sign-in has no native entry: RN's only one is `MobileAccountSignInCard` on Add Environment (`ConnectionsNewRouteScreen.tsx:900`), which is the pairing lane's screen.
- Preview demo: one pending connector approval and an account with one web session, so Deny, Approve and Revoke can be tapped on a device.
## RN #6446 Settings > Notifications (pass-13 R13-01..05, R13-10, R13-11)
- RN reference: goat2 1d97969a768 (GoatBotLocalNotificationsSettings.tsx:57-226, HostNotificationSettingsSection.tsx:102-139, mobile-preferences.ts:143-144, state/preferences.ts:168-174).
- Lock-screen privacy: GOAT Bot second row, preference `goatBotLockScreenPreview` (`safe_generic` | `full`); anything but `full` reads as `safe_generic`.
- Alerts from agents: shown once the computer answers the notification settings read; a missing `agentScope` reads as all agents. Choosing reads the computer, updates with its settings and the new scope, then reads back; an older computer that drops the key reverts with "Update this computer to choose which agents alert you.". Saving any other host setting reads first, sends nothing when that read fails, and keeps the computer's scope.
- Strings: 12 snake_case keys (`notifications_lock_screen_hide_title` and the rest) in all 9 locales from RN; Android `values/strings.xml` carries the same names in English for the key parity test, and the Android lane adds the translations.
- Not built (need client and contract work): the local alert scheduler and sanitizer (R13-06..08) and the host `AgentNotificationScope` / `agent_scope` contract (R13-09). Production still has no `HostNotificationSettingsServing` implementation, so the host sections stay hidden live.

## Settings > Memory (pass 5, PR5c)
- Ported from RN `SettingsMemoryRouteScreen.tsx` (+ `.logic.ts`), `MemoryV2Screen.tsx` (Overview, History, Configure), the legacy `MemoryConnected` browser and detail, `MemoryEditor.tsx` / `useMemoryEditSession.ts`, `MemoryMoveControl.tsx`, `MemoryProjectPicker.tsx`, `MemoryErgonomics.tsx`, the Configure sections (sharing, import, project, generation, sync diagnostics), `memoryReachability.logic.ts`, `memoryUndoQueue.ts` and `InterruptedMemoryUndoNotice.tsx`.
- Route params kept losslessly (environmentId, memorySpaceId, memoryId, resolutionId, projectKey + projectEnvironmentId, threadId + threadEnvironmentId); a cross-environment project or thread is the invalid-link state. GOAT 2 hosts get the V2 tabs, legacy hosts the legacy browser, by host type and permissions (`:225-272`).
- The route registers only on a client that serves the Memory calls (`canLoadMemory`: static, false on live, never resolves a client). The hub probes `loadMemoryReachability` and draws "Memory · {device}" for each reachable connected computer.
- The undo worker and the interruption notice run at app scope (one line in `Sources/App/GoatAppRootView.swift`), as RN mounts them outside the screen.
- "Open report" stays hidden: RN opens the Thread screen, which is not a registered Settings route.
- Missing client calls: every Memory call in `GoatCoreClientProtocol+Memory.swift` (GOAT 2 status, history, settings, sharing, import, projects, legacy list, search, read, write, move, forget, revert, reachability) has no live binding.
