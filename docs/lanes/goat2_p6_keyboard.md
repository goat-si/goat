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
| 1,000 threads: first results at once, no thread-list subscription on open | PARTIAL: no test | slice 1 adds `palette/paletteScale.test.tsx` |
| Settings > Shortcuts screen, rebinding | LANDED | `3682d47c27` (W6-W4), `ShortcutsSettingsScreen.test.tsx` "rebinds a shortcut interactively" |
| Conflict warning | LANDED (code), PARTIAL: no screen test | GOAT 1 `KeybindingConflictWarning` + `keybindingConflictLabels` lifted (`v1/components/settings/KeybindingSettingsParts.tsx:130`, `KeybindingsSettings.logic.ts:219`); slice 1 adds the screen test |
| Saved to `~/.goat2/keybindings.json` | OPEN, needs host | web keeps custom rules in localStorage (`goat2:keybindings.v1`). A web bridge for `keybindings_get` / `keybindings_save` exists (`v1/seam/goat2/keybindingsStore.ts:245`) but nothing attaches it, and goat2-host has neither command. `AppearanceStore` (`crates/goat2-host-core/src/appearance/store.rs`) can read and write `<dataDir>/settings/keybindings.json` but no client frame reaches it. No existing path carries it: `update_settings` has no keybinding field (also noted in `7070c6cacb`), Electron main has no file-write IPC. Split out as a Rust READY (slice 2) |
| Default set: ~35 core from GOAT 1's rules | OPEN | `apps/web/src/v1/packages/shared/src/keybindings.ts` is byte-identical to GOAT 1 (87 rule lines, ~105 resolved rules). Pruning rule asked of the coordinator 2026-12-05 |

## Slices

1. TS: this audit, palette scale proof (`paletteScale.test.tsx`), conflict warning screen test.
2. Rust (READY to the desk): host `keybindings_get` / `keybindings_save` over `AppearanceStore` at `<dataDir>/keybindings.json`,
   `keybindings_updated` pushed to every local window, a `host_status` flag the web gates on.
3. TS: attach the host bridge when the flag is on, live reload on `keybindings_updated`, fake host support, screen
   test that a rebind reaches the host file.
4. TS: the pruned default set.

## Palette scale proof (slice 1)

`paletteScale.test.tsx` connects a `HostClient` to a `FakeHost` holding 1,000 thread cards and presses Cmd+K. In the
same render the palette lists the newest threads (GOAT 1's `RECENT_THREAD_LIMIT` of 12, the 1,000 rows are never
rendered), typing `Thread 0042` finds that one thread from the cards while the body search never answers, and the
client sends zero frames to the host from opening to typing. Raising `RECENT_THREAD_LIMIT` to 2000 makes it fail
(21 thread rows rendered).

