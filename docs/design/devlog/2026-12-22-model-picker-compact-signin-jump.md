# Model picker: compact sign-in strip and one-click jump to the machine that needs it

## Goal

When a provider in the model picker needs sign-in, install or repair, the person sees one short sentence and one button.
The button opens Settings > Providers on the machine that needs the step, with that provider open and its next action
focused. This works the same way for this machine and for another machine. UX approved by the owner (JUN, 2026-12-22).

## Baseline & Audit Evidence

Baseline `ecf48e4289` (`goat2`, 2026-12-22). All findings are read from code at that commit.

- `apps/web/src/providers/ModelPickerPanel.tsx:190-200`: the section header shows a "Sign in" badge that looks like a button
  and is not one. A picker for another machine then shows one sentence with no button and no machine name.
- `ModelPickerPanel.tsx:302-352`: the panel for this machine uses a logo, a title, a body and two buttons, about 120 px of a
  360 px picker.
- `apps/web/src/providers/navigation.ts` and `apps/web/src/app/Workspace.tsx:152-164`: `openProviders` cannot name a machine
  and keeps the machine Settings last showed. A picker for this machine can therefore land on another machine.
- A picker can belong to another machine in two ways. The composers pass that machine's list (`entriesOverride`). Settings >
  General, Memory, Bots & Channels and the New bot dialog instead render the picker inside a provider context of that
  machine (`RemoteProvidersScope`, `ScopedProviderEntries`) and pass nothing. Treating "no list passed" as "this machine"
  would send the second group to the wrong machine.
- `apps/web/src/settings/settingsScope.tsx:141`: whether Settings can open another machine depends on
  `host_status.remoteSettings` of the host this window is connected to. An older host here is what needs the update.
- `apps/web/src/providers/ProvidersMode.tsx`: `instanceId` selects the provider, but nothing moves focus to it or scrolls its
  row into view.
- `settingsSearch` is saved and recorded in back and forward history, so a one-time focus request must not live there.

## Decisions

1. **One strip for both cases.** One sentence (12 px, muted, at most two lines) and one 28 px ink button. No logo, title, card
   or second button. The header badge is hidden while the strip shows. It stays for providers that are ready.
2. **The picker knows its machine.** The provider context carries `machine`. `RemoteProvidersScope` and
   `ScopedProviderEntries` set it. `ModelChip` takes an optional `machine` for callers that pass a list, and falls back to the
   context.
3. **`openProviders({ scopeMachine })`.** A machine id opens that machine. `null` opens this machine. Leaving it out keeps the
   current machine. A pure function in `navigation.ts` computes the new search and `Workspace.tsx` uses it.
4. **Another machine: open, do not start.** The button only opens Settings there. The sign-in starts from that page, where the
   frame names the machine. For this machine the button starts the sign-in or install first, as before.
5. **Focus after the jump.** `openProviders` keeps a one-time request in memory, for one provider on one machine and for 30
   seconds. The provider page takes it when it shows a provider, scrolls the provider's row into view and focuses its primary
   action, or its heading when there is none. Showing any other provider or machine drops the request.
6. **A machine that cannot be opened explains why and shows no button.** Settings opens a machine only while it is online, so
   every other state has a sentence: offline, needs an update, any other unreachable state, removed from the fleet, and an
   older host here. Sign-in also needs `remoteProviderFlows` from the host here, and install needs `remoteProviderSetup`.
   While the state is not known yet the button shows, because Settings handles that wait itself.
7. **Older host copy.** The existing sentence "Update GOAT 2 on this machine to install or sign in to providers on {machine}
   from here" is used. It names the machine and says which one to update.
8. **Arrow.** Drawn as a small icon after the label, so translations stay plain and a long machine name is cut before the arrow.
9. **Repair without a host message** says "Repair {name} to use these models". The old fallback said "this Mac", which is wrong
   for another machine.
10. **Pop-out thread window** (plan review). It has a composer and no Settings, so a jump there did nothing. The strip says to
    use the main window and starts nothing.
11. **New bot dialog** (plan review). The dialog covers the whole window, Settings included. Leaving for Settings now closes it
    and keeps the typed draft, as its Media Studio link already does.
12. **Search results** keep the header badge. No strip shows there, so the badge is the only word for the state.

### Change map

| File (under `apps/web/src`) | Change |
|---|---|
| `providers/navigation.ts` | `ProvidersTarget`, `scopeMachine`, `providersSearch()`, one-time focus request |
| `providers/context.tsx` | `machine` in the context, `useProvidersMachine()` |
| `providers/RemoteProvidersScope.tsx`, `settings/bot/RemoteBotsScope.tsx` | pass the machine |
| `providers/machineSetup.ts` (new) | whether Settings can open a machine now, and its display name |
| `providers/ModelPickerSetup.tsx` (new) | the strip, for both cases |
| `providers/ModelPickerPanel.tsx` | uses the strip, hides the badge, row tooltip, add button scope |
| `providers/ModelPickerNoProviders.tsx` | add button scope |
| `providers/ModelChip.tsx` | `machine` prop |
| `providers/providerFocus.ts` (new), `providers/ProvidersMode.tsx` | take the focus request |
| `providers/ProviderDetail.tsx`, `providers/ui.tsx` | heading can take focus, primary buttons are marked |
| `bot-home/NewBot.tsx` | closes and keeps the draft when leaving for Settings |
| `host/fake-host/scenes.ts` | a fake host with remote settings also advertises the two provider flags |
| `app/Workspace.tsx` | opener uses `providersSearch()` |
| `app/BotChat.tsx`, `agents/AgentDetail.tsx`, `threads/thread-mode/ThreadColumn.tsx` | pass `machine` |
| `bot-home/BotModelDock.tsx` | fallback opener names the bot's machine |
| `i18n/translations/*/providers.json` | new keys in nine languages, unused ones removed |

### Picker callers

| Caller | How it learns the machine |
|---|---|
| Thread composer, new thread, side chat, split pane (`ThreadColumn.tsx`) | `machine` prop from the thread or the Run on choice |
| Bot home composer (`BotChat.tsx`) | `machine` prop from the bot's thread |
| Agent detail (`AgentDetail.tsx`) | `machine` prop from the child thread |
| New bot dialog (`NewBot.tsx`) | context, `RemoteProvidersScope` |
| Settings > General text generation | context, `RemoteProvidersScope` |
| Settings > Memory (`MemoryDreamingBar.tsx`, `MemoryScopedView.tsx`) | context, `RemoteProvidersScope` |
| Settings > Bots & Channels (`BotSettings.tsx`) | context, `ScopedProviderEntries` |
| Settings > Projects | always this machine |
| Pop-out thread window (`ThreadPopoutRoute.tsx`) | `machine` prop through `ThreadColumn`, and no Settings to open |

### Acceptance

| Case | How it is triggered | Expected |
|---|---|---|
| Another machine, sign-in | remote picker, Claude signed out | one sentence naming the machine, one button, no header badge |
| Jump | press it | Settings shows that machine's frame, Claude is open, its Sign in button has focus, no sign-in started |
| Stale machine | Settings last showed machine B, press Sign in in a local picker | Settings shows this machine |
| Context picker | picker inside `RemoteProvidersScope` | opens that machine and does not start a sign-in |
| Offline, needs update, other state, removed, older host | fleet state or a missing host flag | a sentence, no button |
| Pop-out window | no Settings opener installed | a sentence, no button, nothing started |
| Unknown machine name | list passed without a machine | the generic sentence, no button |
| Start fails | host refuses `providerAuth.start` | the error shows inline and the picker stays open |
| Cannot start here | `canAuthenticate: false` | the button is Open Providers |
| Focus is one-time | open another provider afterwards | focus stays where the person put it |

### Checks

`pnpm --filter @goat2/web typecheck`, unit tests for the changed areas, `pnpm check:i18n`, `pnpm check:frontend`,
`pnpm check:ratchets`, and Playwright for the new spec plus `providers`, `no-provider-picker`, `bot-remote-model`,
`composer-machine-picker` and `settings-machine-scope`. Also `pnpm lint:oxlint`, the entry bundle check, `entryIsolation` and
`catalogGroups` tests, and the browser tests that render the picker. `providers.spec.ts` asserts the old heading twice and is
updated. Screenshots before and after in light and dark.

### Plan review

Independent review by `claude-sonnet-5-6` (high), read-only: go with fixes, one blocker. The blocker (pop-out window) and four
smaller findings (host flags, machine states, focus request not tied to a machine, file length limits) are in the plan above.

### Out of scope

Who may sign in remotely, the "no provider yet" text for another machine, native mobile apps, and the host.
