# Lane goat2_p6_keyboard

Owner request (2026-12-05): PRD part6 done-conditions 2 and 3. Cmd+K finds bots, threads, settings entries and
commands and runs them; with 1,000 threads the first results show at once and opening the palette starts no
thread-list subscription (card index only). Settings > Keyboard (GOAT 2's nav label: Shortcuts) rebinds shortcuts,
saved to `~/.goat2/keybindings.json`, with a warning on conflicts; the default set is cut to a core of about 35 from
GOAT 1's rules. GOAT 1 reference: `goat-si/goat` @ `916b5ccc1b2`.

## First audit (origin/goat2 `9cce85520b2`)

| Item | State | Evidence |
|---|---|---|
| Cmd+K palette is GOAT 1's, one palette at the app root | LANDED | `ba5ba0fb0f` (G20), `apps/web/src/v1/seam/goat2/palette/V1CommandPalette.tsx`, `v1CommandPalette.test.tsx` "opens on Cmd+K, renders exactly one lifted CommandPalette dialog" |
| Finds and runs bots, threads, settings entries, commands | LANDED | `v1CommandPalette.test.tsx` "finds live GOAT 2 bots and settings pages", "searches local threads ...", `commandPaletteParity.test.tsx` per-thread actions run host commands |
| Threads come from the card index only | LANDED (code) | palette threads read `HostClient` `state.cards` (`seam/state/entities.ts:108,156`); body search is the separate debounced `search_threads` (P5-S) |
| 1,000 threads: first results at once, no thread-list subscription on open | LANDED `7e0634a682` (slice 1; was PARTIAL: no test) | `palette/paletteScale.test.tsx` |
| Settings > Shortcuts screen, rebinding | LANDED | `3682d47c27` (W6-W4), `ShortcutsSettingsScreen.test.tsx` "rebinds a shortcut interactively" |
| Conflict warning | LANDED (screen test `7e0634a682`, slice 1) | GOAT 1 `KeybindingConflictWarning` + `keybindingConflictLabels` lifted (`v1/components/settings/KeybindingSettingsParts.tsx:130`, `KeybindingsSettings.logic.ts:219`) |
| Saved to `~/.goat2/keybindings.json` | LANDED: slice 2 (Rust) in Desk A train 31b (`9d37699aad4`), slice 3 (TS) after it; was OPEN, needs host | web kept custom rules in localStorage (`goat2:keybindings.v1`). A web bridge for `keybindings_get` / `keybindings_save` existed (`v1/seam/goat2/keybindingsStore.ts:245`) but nothing attached it, and goat2-host had neither command. `AppearanceStore` (`crates/goat2-host-core/src/appearance/store.rs`) could read and write `<dataDir>/settings/keybindings.json` but no client frame reached it. No existing path carries it: `update_settings` has no keybinding field (also noted in `7070c6cacb`), Electron main has no file-write IPC |
| Default set: ~35 core from GOAT 1's rules | LANDED `4df253b99c` + fix-forward `0771d208ae` (slice 4; was OPEN) | before: `apps/web/src/v1/packages/shared/src/keybindings.ts` byte-identical to GOAT 1 (87 rule lines, ~105 resolved rules); now 14 handler-less rules dropped, global core 35 (section below) |

## Slices

1. TS: this audit, palette scale proof (`paletteScale.test.tsx`), conflict warning screen test.
2. Rust (READY to the desk): host `keybindings_get` / `keybindings_save` over `AppearanceStore` at `<dataDir>/keybindings.json`,
   `keybindings_updated` pushed to every local window, a `host_status` flag the web gates on.
3. TS: attach the host bridge when the flag is on, live reload on `keybindings_updated`, fake host support, screen
   test that a rebind reaches the host file.
4. TS: the pruned default set.

## Palette scale proof (slice 1)

`paletteScale.test.tsx` connects a `HostClient` to a `FakeHost` holding 1,000 thread cards and presses Cmd+K. In the
same render the palette lists the newest threads first, at most 12 rendered thread rows (GOAT 1's
`RECENT_THREAD_LIMIT`); typing `Thread 0042` finds that one thread from the cards while the body search is still
pending; and the client sends zero frames to the host between pressing Cmd+K and the typed result. Raising
`RECENT_THREAD_LIMIT` to 2000 makes it fail (21 thread rows rendered). It does not cover the body search itself: a
typed query still sends one debounced `search_threads` (P5-S), which reads the search index, never the thread list.

## Keybindings on the host (slices 2 and 3)

The host part is its own Rust branch, `goat2_p6_keybindings_host` (landed in Desk A train 31b, `9d37699aad4`; terra light
check R1 APPROVE, R2 no host finding):
`keybindings_get` / `keybindings_save` (local UI only, phones refuse) answered from `AppearanceStore`, whose file moves
from `<dataDir>/settings/keybindings.json` to `<dataDir>/keybindings.json` (nothing wrote the old path); GOAT 1's
bounds (256 rules, key and command 1 to 64, when 1 to 256); `keybindings_updated` to every local window after a save;
`host_status.keybindings`; `keybindings_save` `ifAbsent` writes only when the file does not exist yet, and every save
creates the file, even of an empty list. Test: `crates/goat2-host/tests/keybindings_ws.rs` (real server, two windows).

Slice 3 (TS, landed after the host branch; light check R1 and R2 each found one P1, both fixed with tests):

- `HostClient`: `watchKeybindingsCapability`, `getKeybindings`, `saveKeybindings`, `watchKeybindingsUpdated`.
- `v1/seam/goat2/keybindingsHostSync.ts` (`connectKeybindingsHost`, mounted beside the appearance sync in `App.tsx`)
  attaches the existing `keybindingsStore` host bridge when `host_status.keybindings` turns on (a repeated host status
  does nothing; a dropped connection turns it off, so a reconnect reads the file again) and applies
  `keybindings_updated` pushes. An older host gets no keybindings frame and rules stay in this browser profile.
- Rules saved in browser storage before the host kept them move into the host file once, before the bridge attaches,
  with `ifAbsent`: a host that already has a file (even one where someone cleared every shortcut) keeps it and this
  profile takes it. The move is marked done (`goat2:keybindings.hostMoved.v1`) only after the host answered; a
  refusal keeps this profile's rules and the bridge detached until the next connection.
- While no bridge is attached (the move waiting for its answer, after a refused move, or with the connection down)
  edits go to this profile only; the next attach then saves this profile's rules to the host instead of reading the
  host's, so such an edit is never replaced by an older host file (light check round 2 P1).
- `keybindingsHost.test.tsx` (Settings > Shortcuts with a real `HostClient` and `FakeHost`): a rebind reaches the host
  file and the Open keybindings.json path; another window's save shows as Custom; one read per connection; an older
  host gets no keybindings frame; the move into a host without a file; no move over a cleared file; a refused move
  keeps the browser's rules; an edit made while the move waits, while the connection is down, or after a refused
  move reaches the host. Mutations: attach off fails 3, attach on every status fails 1, no `ifAbsent` fails 1,
  marking before the answer fails 1, reading instead of sending after a detached edit fails 3.


## Default set (slice 4, coordinator decision A, 2026-12-05)

GOAT 1's default rules (`packages/shared/src/keybindings.ts:168-300` @ `916b5ccc1b2`, lifted to
`apps/web/src/v1/packages/shared/src/keybindings.ts`, now an `adapted:` lift in `scripts/v1-lift.d/shortcuts.txt`)
less the rules GOAT 2 has no handler for. The global core (rules that hold anywhere, outside a feature's focus) is 35
commands (`defaultKeybindings.test.ts` counts it: palette, files, project search, find, new thread (3), sidebar,
activity, back, forward, previous and next thread, `mod+1`..`mod+9`, side chat, terminal, right panel toggle and close,
diff, usage, theme and appearance, model, effort, machine, mode, workspace, stash, steer queued, pin, settle, copy
reference, open in editor). Feature keys (terminal panes, file tree and file view, preview, usage page, model picker,
composer send keys, right panel new) stay as feature defaults; Settings > Shortcuts shows and rebinds all of them.

Dropped (no GOAT 2 handler; a person can still bind the command in keybindings.json):

| GOAT 1 rule | GOAT 1 line | Why no handler |
|---|---|---|
| `f6`, `shift+f6`, `mod+f6`, `mod+shift+f6` workspace.focusNext / focusPrevious | `:170-173` | GOAT 2 has no workspace focus controller (`v1/seam/lib/workspaceFocus.ts:3`) |
| `mod+shift+b` threadPanel.toggle | `:179` | no thread panel command; only listed for forwarding in `BrowserDocumentFrame.tsx:76` |
| `mod+alt+shift+t` themeEditor.toggle | `:239` | the theme editor is not in GOAT 2 (the seam shows a "not available yet" toast); the palette item stays |
| `alt+arrowup` thread.editQueuedMessage | `:242` | no handler (GOAT 1 `ChatView.tsx:2814` editLatest not lifted) |
| `mod+alt+enter` composer.sendAndNewThread | `:254-258` | no handler |
| `mod+alt+shift+j` goatBot.nextAsk | `:259` | no handler |
| `mod+n` notes.new, `mod+\` notes.toggleList | `:265-266` | Notes is not in GOAT 2 |
| `mod+shift+g` composer.branch | `:273` | no handler (GOAT 1 `composerShortcuts.ts` branch picker not lifted) |
| `mod+shift+k` pullRequest.copyNumber | `:274` | no handler |
| `mod+z` thread.undo | `:283` | no handler |

Wired instead of dropped, because the PRD keeps them in the core and GOAT 2 already renders their targets:
`composer.host` / `composer.effort` / `composer.mode` / `composer.workspace` (`mod+shift+h/e/a/x`) open the composer
control as GOAT 1's `openControl` did (`ChatComposer.tsx:3043-3061`: the visible enabled
`button[data-composer-shortcut~=…]`, preferring the focused composer), and `thread.steerQueuedMessage` (`mod+shift+enter`)
steers the first queued message of a running thread (`ChatView.tsx:2812` steerNext; the strip's Steer button carries
`data-queued-steer` with its thread id while the thread runs; only the active thread's queue is steered, never from a
side chat). `composer.stash` (`mod+s`) stays: the composer handles Mod+S itself
(`promptStashStore.ts` `isPromptStashShortcut`).

Not in this slice: the PRD's inbox shortcut and next "needs answer" pane (`⌘⇧U`) have no command yet; `mod+1`..`mod+9`
already switch rail slots (main bot, rail bots, Threads, Inbox, Fleet) outside the thread list (`v1ShortcutsDispatch.ts`
`jump_slot`).

Known limits of the steer shortcut (light check P2): a collapsed queue hides its Steer buttons, so the shortcut does
nothing until it is expanded; with the send key set to Mod+Enter the composer takes Mod+Shift+Enter as its alternate
send first (`ComposerPromptEditor.tsx:381-400`), as GOAT 1's composer did with that setting.

Restored 2026-12-05 (CI fix-forward of `4df253b99c0`): `mod+shift+t` view.reopenClosed (GOAT 1 `:187`) and
`mod+shift+j` preview.toggle (`:189`) are defaults again. goat2_ts_p3_right_sidebar_parity had landed their handlers
the same day (`f738f65120e`, `9b277a26eaf`, `1655664a6ff`: reopen a closed right panel view, toggle the browser) and
`rightPanel/panelKeyboard.browser.test.tsx` needs them; my handler check ran on an older base. 14 rules stay dropped; the
global core is 35 commands.
