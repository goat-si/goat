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
8. Note after a change in a chat that has already run: "Saved for this Claude account. This chat uses it the next time
   Claude starts."
9. Nine locales, unit tests, a Chromium test for hover / click / keyboard, Rust tests for the new field.

## Decisions

- The status line shows the real compaction point (367k for a 400k window), because that is where the pin sits.
- Presets above the model's context stay available. The host then reports no threshold and the line says the context
  compacts automatically.

## Proofs

Pending.

## Open

Pending.
