# goat2_plan_off_snapshot_off: Plan mode off, composer snapshot button off by default

Owner request 2026-12-05. Two rules:

1. Plan mode is disabled everywhere. Nobody can reach a Plan/Build control, every thread runs in default mode, and
   the host refuses Plan from any client or agent.
2. The composer's "Take snapshot" button is off by default. It shows only after the person turns on
   Settings > SnapShots > Enable SnapShots.

Code is kept behind off switches, not deleted. Deleting would touch the Plan port across host, engines, contracts and
both apps for something the owner may bring back. The switches are:

| Where | Switch | Effect when off |
|---|---|---|
| goat2-host (authority) | `HostOptions::plan_mode_enabled`, now `false` in `HostOptions::new` (`crates/goat2-host-core/src/core/mod.rs`) | refuses `interactionMode: plan` on `start_thread`/`change_thread`, MCP `thread.start`/`thread.launch`/`task.create` and remote launch/task; accepts `default`/`inherit` and omission; a card saved in Plan is served and run as default; every provider entry reports `planMode.supported: false` and `showInteractionModeToggle: false` (existing `plan_mode_support(..., enabled)`) |
| web + desktop | `PLAN_MODE_ENABLED = false` in `apps/web/src/threads/planMode.ts` (was `PLAN_MODE_UI_ENABLED = true` in ThreadMode.tsx) | no Plan/Build toggle in the composer (new and started threads), no `/plan` or `/default` command, `start_thread` carries no `interactionMode`, a thread saved in Plan shows and sends as default |
| phone | `PLAN_MODE_ENABLED = false` in `apps/mobile/src/state/legacy-plan-mode.ts` | Settings > Threads > Legacy "Plan Mode" switch hidden (and its search term), a saved preference ignored, no `/plan`/`/default` command in the thread or new-task composer, every draft, queued message and saved plan thread resolves to default |
| demo host | `FakeOptions.planModeEnabled` now defaults to `false` (`apps/web/src/host/fakeHost.ts`) | same rules as goat2-host: Plan refused, explicit default accepted, saved plan threads load as default |

The host option is the real switch: with it off the provider entries already tell every client that Plan is
unsupported, so even an old client hides the toggle, and a client that still sends `plan` is refused. The two
client constants keep Plan off against an older host that still offers it. To bring Plan back, flip all three.

Before this change a host with `plan_mode_enabled = false` refused every explicit `interactionMode`, including
`default`. Today's web client sends `interactionMode: "default"` on every local `start_thread`, so flipping the host
alone would have broken thread starts from current clients. The host slice therefore accepts `default`/`inherit` and
refuses only `plan`.

There is no Plan entry in the web command palette or the web Settings pages (GOAT 2 never had the v1 Legacy section on
web); the thread header shows no mode. Provider-native modes that a provider itself calls "plan" (an ACP agent's own
`/plan` command, a provider option such as Claude's permission mode) are provider features and stay as they are.

## Snapshot button: why it showed and the real gate

`ComposerSnapShotButton` (`apps/web/src/v1/seam/goat2/composer/ComposerSnapShotAction.tsx`) rendered whenever the
composer had an uploads port. It read the desktop SnapShot settings only for the shortcut hint. The v1 contract field
`snapShotEnabled` (`packages/v1/contracts/src/settings.ts:429`, default false) is read by nothing in GOAT 2. The real
setting is the desktop app's SnapShot settings (`enabled: false` in `DEFAULT_SNAPSHOT_SETTINGS`,
`apps/desktop/src/snapShot/shortcut.ts:24-25`), which Settings > SnapShots > "Enable SnapShots" writes
(`apps/web/src/settings/SnapShotSettingsPage.tsx`). The fix was a missing check: the button now renders only when
that state says `settings.enabled === true`. In a browser there is no desktop state, so it never shows there. The
phone has no snapshot button (only status and usage "snapshot" data), so nothing changes on mobile.

## GOAT 1 comparison (origin/dev 905c3e48af9)

- Plan: v1 hides the toggle unless the Legacy setting `planModeEnabled` (default false,
  `packages/contracts/src/settings.ts:387`) is on and the provider allows it (`ChatView.logic.ts:600-602`;
  toggle `ComposerFooterControls.tsx:53`; Settings switch `LegacyFeaturesSection.tsx:45-47`; phone
  `SettingsThreadsRouteScreen.tsx:278-288`, `new-task-flow-provider.tsx:400-403`,
  `use-composer-command-menu.ts:120-121,146,218-224`). GOAT 2 had the web toggle always on and the phone's thread
  composer offered `/plan` without the preference. GOAT 2 is now stricter than v1: no opt-in anywhere, and the host
  refuses Plan. Not verified in v1: whether its server refuses `interactionMode: plan` from clients or MCP tools.
- Snapshot: v1 has no composer snapshot button. Snapshots come from the global shortcut and the command palette
  (`SnapShotSetupDialog.tsx:65`), turned on by the SnapShot settings switch (`SnapShotSettings.tsx:404-409`);
  `snapShotEnabled` defaults to false (`packages/contracts/src/settings.ts:429`). GOAT 2 keeps its composer button
  (S4-08) but behind the same switch, so with default settings both apps show none.

## Tests (red first)

- Web screen: `apps/web/src/threads/planMode.component.test.tsx` "production plan switch": the real `ThreadColumn`
  with a Plan-capable provider renders no toggle and no `/plan` option, starts without `interactionMode`, and a
  thread saved in Plan shows no toggle and sends `/plan` as text. Failed before (toggle showed "Plan").
- Demo host: `apps/web/src/host/fakeHost.planMode.test.ts`: default host refuses Plan start/change, accepts
  explicit default, loads a saved plan thread as default.
- goat2-host: `plan_mode_off_by_default_refuses_plan_and_serves_saved_plan_threads_as_default` (host slice).
- Snapshot: `apps/web/src/v1/seam/goat2/composer/ComposerSnapShot.test.tsx` "off until Settings > SnapShots
  enables it": real composer + real desktop SnapShot IPC: no button by default (desktop and browser), button after
  `updateDesktopSnapShotSettings({ enabled: true })`, gone again after turning it off. Failed before.
- Phone screen: `apps/mobile/src/features/settings/SettingsThreadsRouteScreen.planMode.test.tsx`: no "Plan Mode"
  switch with the saved preference on; `legacy-plan-mode.test.ts` and the command-menu test cover the resolvers.

## Slices

- TS slice (this branch, `goat2_plan_off_snapshot_off`): web, desktop renderer, demo host, phone, this doc.
- Host slice (`goat2_plan_off_host`): goat2-host-core only; touches core/{commands,mcp_ops,actor}.rs, so it goes to
  Desk A.

