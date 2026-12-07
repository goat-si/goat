# Provider order (goat-si/goat#4257)

Branch `goat2_feat_4257_provider_order`, based on `origin/goat2` `6a58c05b5a`.

## Plan

The person reorders providers in Settings > Providers; the model picker's provider rail follows the same order.

- Host setting `providerOrder` (`HostSettings::provider_order`, person-only, `SETTINGS_SCHEMA` `writableBy: person_only`,
  not readable by agents), set only by the UI socket's `update_settings`; `goat2 settings` (human CLI) can set it too.
  `update_settings` refuses a list that is not distinct v1 instance slugs (at most 128). Peer settings frames redact it
  like the other id lists.
- `providers/view.ts` `addedProviders(..., order)`: listed ids first, every other one after in the built-in kind order
  (a new provider comes last once an order was saved, since a save lists every shown provider); ids the host no longer
  reports are skipped and drop out at the next save.
- Settings > Providers (`ProvidersMode.tsx`, `ProviderOrderList.tsx`): a grip per row; drag it, or focus it and press
  Up/Down; the move is announced in a polite live region; the new order shows at once and stays until the host's frame
  carries it; a refused save puts the rows back and says why. No reordering while the list is filtered by a search.
  The order is read and saved for the machine the settings scope names ("All environments" saves it on every online
  machine, which also covers the issue's fleet-sync ask for machines that are online).
- The model picker (`ModelChip.tsx` `ModelPicker`) reads this machine's order.

## Audit

- GOAT 1 (`916b5ccc1b2`) has no provider order; its dnd-kit list setup (RightPanelTab, LegacySidebar projects) and the
  `instanceOrder` rank rule are reused. Orca PR #34026 has the grip + arrow-key pattern; ported with its header.
- The shipped surfaces are GOAT 2 native (`providers/ProvidersMode.tsx`, `providers/ModelChip.tsx`); the lifted v1
  `ProviderSettingsPanel` / `ProviderModelPicker` are not on these paths, so no lifted file changed.

## Limits

- A thread on another machine (picker with `entriesOverride`) uses this machine's order; instance ids are shared across
  machines (`codex`, `claudeAgent`, ...), so the usual case matches.
- No automatic sync to offline machines; "All environments" saves on the machines online at the time.

## Review round 1 (Codex gpt-6.1-terra xhigh, local, on `5cbd045785`): REQUEST_CHANGES

- P1: a host build from before the setting ignores the unknown `providerOrder` field in `update_settings` and still
  answers ok, so the order would never persist. Fix: the host always serializes `providerOrder`; the web only offers
  reordering when the host's settings frame carries the field (`providers/providerOrder.ts`).
- P2 (three, optimistic state): the saved order now lives in a reducer (`providerOrderReducer`): it shows the newest
  saved order, treats frames that repeat an earlier order this screen saved as echoes, drops the pending order once
  the host carries it or another new order arrives, ignores frames that change other settings, and puts the host's
  order back when the newest save is refused.
- P2: a disconnected local feed kept its last frame; reordering is now off while this machine is not connected.
- P2: `settings.json` read bypassed the id checks; the file reader now keeps only valid, distinct ids, at most 128
  (`provider_order::keep_valid`).
- Moved the host round-trip test to `crates/goat2-host/tests/provider_order_ws.rs` (the `goat2-host-src-lines`
  ratchet only lets `crates/goat2-host/src` shrink).
## Review round 2 (`fa64719372`): APPROVE

No P0/P1. Two P2s fixed before the PR opened, red-first: a refused move followed by a move back to the host's order left a stale pending order (`providerOrderReducer` now clears pending when a frame carries it and drops refused saves from the echo list), and an older move's late refusal showed an error over a newer saved move (only the newest move reports a refusal).

## Check

Commands and results are in the PR body; NOT RUN: `cargo test --workspace`, mobile, macOS/Windows host runs, packaged-app Playwright e2e.
