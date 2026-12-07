## Summary

Closes #4257.

Providers used to appear in a fixed built-in order in Settings > Providers and in the model picker's provider rail, so someone who mostly uses Oh My Pi or OmO had to hunt for them on every model switch. Now you can reorder the providers in Settings > Providers, and the picker's rail shows the same order.

- **Reorder:** each provider row has a grip. Drag it, or focus it and press Up or Down. Every move is announced in a polite live region in the current language ("OmO moved to position 7 of 10."), and keyboard focus stays on the grip that moved. Reordering is off while the list is filtered by a search.
- **Stored on the host:** the order is a new person-only host setting, `providerOrder` (`HostSettings::provider_order`). It has a `SETTINGS_SCHEMA` entry with `writableBy: person_only` and `readableByAgent: false`. Only the local UI's `update_settings` and the human `goat2 settings` CLI can set it. `update_settings` refuses anything other than distinct v1 provider instance slugs, at most 128. The `settings.json` reader keeps only valid ids, and the peer settings boundary redacts the list like the other id lists.
- **New and removed providers:** providers you ordered come first. Any provider not in the saved order (a new one) comes after them, in the built-in order. An id the host no longer reports is skipped, and the next save drops it.
- **Machines:** the order belongs to the machine named by the settings scope. A remote machine has its own order, and "All environments" saves it on every online machine, which covers the issue's fleet-sync request for machines that are online. The picker uses this machine's order.
- **Older hosts and offline:** reordering only appears when the host's settings frame includes `providerOrder`, because an older host would accept the write and silently drop it. It is also off while this machine is disconnected. A save the host refuses puts the rows back and shows why.

Prior art (recorded in `docs/PROVENANCE.md`): GOAT 1 has no provider ordering. The grip with arrow-key moves is ported from Orca PR #34026 (`NativeChatQueuedMessageRows.tsx` @ `1c4d4a03bc81`, MIT, header kept). It runs on GOAT 1's dnd-kit list setup (`RightPanelTab.tsx:309-328`, `LegacySidebar.tsx:3139-3140` @ `916b5ccc1b2`), and the ranking uses the same rule as v1's `modelOrdering.ts` `instanceOrder`. No lifted v1 file changed: both shipped surfaces are GOAT 2 native (`providers/ProvidersMode.tsx`, `providers/ModelChip.tsx`).

Devlog: `docs/design/devlog/2026-12-07-provider-order.md`.

## Screenshots

Both shots use the same demo providers. The saved order puts OmO and Pi first, and Pi's grip has keyboard focus.

Before: fixed built-in order in Settings > Providers and the picker rail.
![before](https://raw.githubusercontent.com/goat-si/goat/3ec3522720c6192c7417734647daa0b24e56577b/pr/feat-4257/7bb81fad30-provider-order-before.png)

After: the saved order in both places, with the reorder grip shown.
![after](https://raw.githubusercontent.com/goat-si/goat/3ec3522720c6192c7417734647daa0b24e56577b/pr/feat-4257/7bb81fad30-provider-order-after.png)

## Verification

Red first: each new test failed before its change and passes after it.

- `apps/web/src/providers/ProvidersMode.order.test.tsx` (jsdom screen test): arrow-key moves on the grip with the save and announcement, saved order with a new provider last and a removed one gone, revert on refusal, no grip while searching, two quick moves with an echoed frame, no grip on an older host or while offline.
- `apps/web/src/providers/ProvidersMode.drag.browser.test.tsx` (Chromium, real pointer drag): drag OmO onto Cursor, then check the order, the save and the announcement.
- `apps/web/src/providers/ModelChip.order.test.tsx`: the picker rail follows the saved order.
- `apps/web/src/providers/providerOrder.test.ts` and `view.test.ts`: order state and ranking.
- `crates/goat2-host/tests/provider_order_ws.rs` (real server over WebSocket): the order is saved to `settings.json`, broadcast on `subscribe_settings`, and a duplicate, bad id, null or over-long list is refused without changing it.
- `goat2-contracts` `settings_file_keeps_only_valid_distinct_provider_order_ids`.
- Schema count tests (40 settings, 22 person-only) in `goat2-host-core`, `goat2-host-cli` and `mcp_control_extended`.

Commands run on this head:

- `cargo fmt --all --check`: ok.
- `cargo clippy --locked --all-targets -p goat2-contracts -p goat2-host-ports -p goat2-host-core -p goat2-host-cli -p goat2-host -- -D warnings`: ok.
- `cargo test --locked -p goat2-contracts -p goat2-host-ports`: ok.
- `cargo test --locked -p goat2-host-core --lib`: 1254 passed.
- `cargo test --locked -p goat2-host-cli`: ok.
- `cargo test --locked -p goat2-host --lib --test provider_order_ws --test mcp_control_extended --test remote_settings --test remote_settings_mcp --test client_settings_ws --test inbox_frames --test worktree_restore`: ok.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: regenerated `packages/contracts-rs`.
- `pnpm -r typecheck`: ok.
- `pnpm check:ratchets`: ok.
- `node scripts/check-web-i18n.ts`: 9 languages, 0 missing keys. The four new strings are in all 9 locales.
- `python3 scripts/v1-lift.py --check`: 0 problems.
- `vitest --project unit src/providers src/settings src/host`: 1099 passed.
- `vitest --project browser src/providers`: ok.

Local review: Codex gpt-6.1-terra at xhigh, two rounds. Round 1 found one P1 (older hosts silently ignore the field) and four P2s (stale optimistic state, quick moves, offline, file read). All were fixed in the second commit with red-first tests. Round 2: APPROVE (no P0/P1); its two P2s (a stale saved order after a refused move, and a stale error from a late refusal of an older move) were fixed before this PR opened, red-first.

NOT RUN: `cargo test --workspace` (only the touched crates and the host tests listed above ran), mobile (no mobile change), macOS/Windows host runs (no platform-specific code), and Playwright e2e of the packaged app.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed.
- [x] Security-sensitive changes were explicitly reviewed: settings access stays person-only, nothing new is agent-readable, and the peer boundary redacts the list.
- [x] Contributor attribution: not applicable (no carried work).
