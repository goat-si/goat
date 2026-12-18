# Mobile model and effort picker: one sheet, two stages

## Goal

The composer's model and effort controls on iPhone become one sheet with two stages (owner-approved Option A,
artifact v14 "원-시트 2단 확장"):

- Stage 1, the effort sheet: Speed (top left) and options (top right) corners, the effort as the title, the model as a
  bridge into stage 2, a recessed slider with step labels, Persistent on its own ∞ switch beside the slider, Claude
  Ultracode as the slider's last step, and one hairline footer of dropdowns (Speed, options, Runtime).
- Stage 2, the model picker in the same sheet: collapse and close bar, a horizontal provider dock that opens on the
  model's provider, a card with its own search at the top and rows without checkmarks, and the effort deck and footer
  pinned in the thumb zone.
- The composer trigger shows Persistent as ∞ (no word) and Fast or Ultrafast as one or two monochrome bolts; Standard
  shows no bolt (owner rule, aligned with web Wave 5E).

Out of scope (owner): the thread top header, apps/web, contracts, Rust.

## Baseline & Audit Evidence

- Baseline: origin/goat2 aaf8b74f35f (2026-12-18).
- Inferred from code: the popover route (ThreadSettings, NewTaskThreadSettings) was a content-sized form sheet that
  pushed a second form sheet (ThreadModelPicker) for the catalog; that push is the jarring transition the owner named.
- Inferred from code: Persistent is the persistenceMode boolean (crates/goat2-engine-codex/src/probe/models.rs removes
  "persistent" from the efforts and adds the boolean); with it on, Codex sends effort "persistent"
  (crates/goat2-engine-codex/src/runtime.rs), so the slider step is not in effect while Persistent is on.
- Inferred from code: Ultracode is a Claude boolean next to the effort select
  (crates/goat2-engine-claude/src/catalog.rs with_ultracode_toggle); the old Ultracode effort ran at Extra High
  (packages/shared/src/model.ts withLegacyUltracodeEffort).

## Decisions

- One route, two stages (apps/mobile/src/features/threads/ThreadSettingsStages.tsx): the stage sets the sheet height
  through contentStyle (measured content for stage 1, the popover cap for stage 2), so no second sheet is pushed. The
  ThreadModelPicker routes stay registered for other callers.
- Persistent leaves the slider: a slider step while Persistent is on sets the effort and persistenceMode false in one
  selection update (thread-settings-session.tsx applyOptionChanges).
- Ultracode folded in as the last step: that step sets ultracode true and effort xhigh when the model offers it;
  an ordinary step turns Ultracode off. Mobile therefore cannot pair Ultracode with Max or High (reviewer note,
  accepted with the owner spec).
- Speed, options and Runtime use the native Menu (UIMenu on iOS), so footer dropdowns in stage 2 never clip off
  the top of the screen (IMG_3443 lesson).
- The options dropdown label lists only values that differ from their defaults, falling back to "Options".
- Stage 2 keeps the old catalog's features: provider update notice, legacy and hidden model filters (a filter menu in
  the search line), pull to refresh and the refresh on open, favorites, and a bot's inherited model choice.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/5d5e0ea7 | mobile picker lane | apps/mobile only | see PR |

## Verification Proofs

See the PR description for the commands, results and the exact head.

## Open Gaps

- Android was not run on an emulator (NOT RUN); the Android paths are covered only by code and unit tests.
