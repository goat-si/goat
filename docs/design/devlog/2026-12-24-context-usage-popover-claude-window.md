# Context usage popover and Claude auto-compact window

## Goal

The context usage ring's popover shows how full the window is and where automatic compaction starts. Chats on a
Claude account can pick `Auto / 200k / 400k / 1M` there, and Settings > Providers > Claude > Details offers the same
presets.

## Baseline & Audit Evidence

Baseline `2634dfb3092` (goat2, 2026-12-24). Observed by reading the code:

- `ServerProviderEntry.config` lists setting names, never values (`crates/goat2-contracts/src/provider.rs:721`), so no
  client can tell which window is saved. `code_mode` is the precedent for publishing one harmless value
  (`provider.rs:739`, `crates/goat2-host-engines/src/providers/entries.rs:406`).
- Claude compacts 33,000 tokens before the window, and a window at or above the model's context never applies
  (`crates/goat2-engine-claude/src/usage.rs:367,530`). A 400k window therefore compacts at 367k.
- The window is captured when the host starts the Claude session (`providers/launch.rs:253`, environment of the
  launch). A turn reads that captured launch (`engine/inner_process.rs:19`), and a relaunch inside the session reuses it
  (`engine/inner_control.rs:635`). Only a stale program or an ended session makes the host start a new one
  (`goat2-host-core/src/core/actor/permit.rs:376-409`), for example after an idle stop (120 s focused, 30 s otherwise,
  `limits.rs:152,155`). So a saved window does not apply "next turn"; it applies the next time Claude starts.
- `set_provider_instance` replaces name and enabled state, and patches `config` per key (`providers/instances.rs:90`).
- `useMachineProviders` reads a remote catalog once (`apps/web/src/providers/machineProviders.ts:23`), so it cannot show
  a value saved a moment ago. `RemoteProvidersScope` gives a live feed and routes commands to that machine.
- `ThreadColumn.tsx` has 1000 lines and `BotChat.tsx` 998, at the 1000-line ratchet.

## Plan

1. Contract and host: `ServerProviderEntry.autoCompactWindow?: number` (u32, optional, additive), filled for
   `claudeAgent` when the saved value is valid. Regenerate `packages/contracts-rs`. Absent on an older host.
2. `apps/web/src/providers/AutoCompactPresets.tsx`: preset list, reading an entry into auto / tokens / unknown, the label
   format and one `role="group"` control with `aria-pressed` buttons. Busy uses `aria-disabled` so focus is kept.
   Unknown (name listed, no value) highlights nothing.
3. `apps/web/src/threads/ContextAutoCompact.tsx`: the popover section. Writes `wireInstance(entry)` plus
   `config.autoCompactWindow` only, from the live provider entry. A thread on another machine mounts
   `RemoteProvidersScope` and stays disabled until that machine's list arrives; a refusal is shown as text.
4. `ContextUsageRing.tsx`: 280px popover with header, meter with threshold pin, token row, status line, details,
   the Claude section and actions. Ring gets neutral / amber / danger tones and a tick that stands clear of the arc.
   Styles move to `contextUsage.css` for hover and focus-visible states.
5. Hover and focus: the close timer checks whether the pointer or focus is still inside, so pressing a preset in a
   browser that does not focus buttons, or clicking plain text, does not close the popover.
6. Wiring on the existing lines of `ThreadColumn.tsx` and `BotChat.tsx`: `key`, `provider`, `machine`. An opening
   thread passes no provider, so a remote thread can never write to this machine.
7. Settings row: the same presets next to the number field, and the saved value next to "Configured".
8. Note after a change in a chat that has already run (wording under Decisions).
9. Nine locales, unit tests, a Chromium test for hover / click / keyboard, Rust tests for the new field.

## Audit and review

Plan audit (independent, Opus 5.6 high): GO-WITH-FIXES, three P1, all fixed.

- Every settings write replaced the provider row with "Checking status…", so picking a window hid "Compact context" and
  the models. `set_instance` now keeps the row when only `autoCompactWindow` differs.
- A bot chat on another machine looked its account up in this machine's list. `BotChat` now reads the other machine's
  list once and shares it between the model picker and the ring.
- With "Compact context" disabled the presets could not be reached by keyboard. Focus goes to the first usable control,
  and Tab past either end returns to the ring.

Code review of `4e25854a86` (independent, Opus 5.6 high): GO-WITH-FIXES, no P0 or P1. Its two P2 and four P3 are fixed
in the next commit. There was no second round, because no finding was blocking.

## Decisions

- The status line shows the real compaction point (367k for a 400k window), because that is where the pin sits.
- The note says "Each chat uses it from the next time Claude starts". The client cannot see a restart: a changed
  threshold is not proof of one, so the note does not try to detect it.
- Presets above the model's context stay available. Claude then reports no threshold, the pin disappears and the line
  says the context compacts automatically.
- Amber close to compaction, and presets next to the number field in Settings, are owner requests of 2026-12-24.
  `DESIGN.md` names the first one.

## Proofs

Observed on the branch, macOS, 2026-12-24:

- `cargo test -p goat2-contracts` and `cargo test -p goat2-host-engines --lib settings::`: pass.
- `cargo test -p goat2-host-core --lib providers::`: 32 pass. `saving_only_the_auto_compact_window_keeps_the_checked_row`
  failed before the fix.
- `cargo clippy -p goat2-contracts -p goat2-host-engines --all-targets -- -D warnings`: clean.
- Web typecheck, `check:i18n` (0 problems), `check:ratchets`, `check:frontend`, `check:parity`, discipline, entry bundle:
  pass.
- Web unit suite: 10,963 pass, 2 fail on a loaded machine (`keybindingsHost`, `ThreadSidebarVirtualList`, both over 5 s
  and untouched here); both pass when run alone.
- Chromium: 34 pass in the 8 files that render the ring or its popup, including AA contrast of every text in both
  themes and three locales at 320 px.
- The stay-open test and the other-machine bot test fail when the code they guard is removed.

NOT RUN: `cargo test -p goat2-host` and a workspace check, Clippy for `goat2-host-core`, a live Claude session, two real
machines, an actual older host, Safari.

## Open

- `set_provider_instance` replaces the account's name and on/off state. The popover sends the ones in the current list,
  so a change made elsewhere in the same moment can be overwritten, as with every Settings write today.
- The native apps do not offer the window yet.
