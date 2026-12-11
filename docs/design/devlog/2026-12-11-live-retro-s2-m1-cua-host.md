# Live retro 20261211.1: built-in computer-use skill contracts (S2) and CUA host fixes (M1)

## Goal

Agents driving macOS desktop apps stop losing their first cells and their follow-up inputs to
host behavior the 20261211.1 live field retro recorded: undocumented `screen.discover()` and
`observe()` shapes, a `save_panel_restricted` refusal with no reason, Close/Done buttons and token
fields reported as `unknown_outcome` (later inputs of the cell `not_run`), Finder's "Copy N Items"
refused as a foreign clipboard, and no way to see which Finder rows are selected.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` d6eb0895143 (includes #5227). Branch `goat2_live-retro-s2-m1-cua-host`.
- Inferred from code at the baseline:
  - `crates/goat2-screen-cell/src/prelude.js` (runObserve): two or more of `after`/`query`/`depth`/`within` throw
    `invalid_argument` with nothing sent; `within` without a prior read throws `stale_reference`; a query read
    replaces the cached observation (`remember`), so `{ id }` outside the hits fails `target_missing`. A
    prelude-thrown error loses its code in the cell's failure frame
    (`crates/goat2-screen-cell/src/protocol/evaluate.rs` failure) and the host tags it `script_error`
    (`crates/goat2-host-screen/src/screen/child/replies.rs` classify_script_error_frame).
  - `screen.discover()` windows are the driver's `WindowInfo` rows (`vendor/cua-driver-contract/src/windows.rs`),
    snake_case, no `bundle_id`; apps rows (`AppInfo`) have no windows array. `selectText` occurrence is
    zero-based (v1 contract text in `packages/v1/contracts/src/screenTargetApi.ts`).
  - `driver_replies/pre_dispatch.rs` overwrote the refusal detail with the code itself.
  - A driver `partial` category or an `unverifiable` error became `unknown_outcome` and set the cell halt
    (`goat2-host-screen` `child/replies.rs`, `child/app_call.rs`), with no way to lift it inside the cell.
  - `desktop/guards.rs` is_copy_label matched only exact "Copy"/"Cut".
  - Rows carried `selected` in elements, but the cell only reads `indexedText` (prelude strips elements).
  - `element_not_actionable` fell to generic Tier 2 guidance; the host adds no wait or retry for it.
    `foreground_user_active` already routes as user interaction (Retry after the driver's delay); unchanged.
- Reported (lane brief): the driver-side half lives in a separate upstream driver PR.

## Decisions

- Sub-reason: the first `refusal.reason` / `reason` / `sub_reason` / `detail` token that passes the
  SafeRefusalCode grammar becomes `detail` (pass-through `refusal.detail`, thrown AppError detail). Known
  tokens (`dotfile_or_traversal`, `unreadable_panel_folder`, `executable_extension`) get static guidance;
  prose or paths never cross. The generic save-panel text no longer says the panel is off limits.
- Expected change: only inputs meant to close their window (close button, Close/Done/OK/Cancel
  button, cmd+w) or value writes qualify, and only when the driver itself answered `partial` or an
  `unverifiable` error (never a transport loss, timeout, GOAT refusal or stop). A dismissal is proven by
  the host's own complete `list_windows` of the pid without the bound window; a reconfiguration only by
  the driver's `committed: "committed"` verdict, never with `keys_sent: false`. Review rounds 1-3
  rejected inferring a commit from the window tree (suggestions, search rows and other controls look
  the same), so no tree inference remains.
- Cell halt (owner addendum): a single app call that halts records its call id and target; a
  fresh full or depth or diff read of that same target, delivered with a result, lifts it. Query
  and page reads, other targets, batch or phone halts, and oversized reads lift nothing.
- Clipboard: Finder "Copy N Items", `Copy "name"` (straight or curly quotes) and Korean forms count as the
  cell's copy; "Copy Style", "Copy … as Pathname" do not.
- `[selected]` is appended to numbered lines of selected row-like elements at render time
  (`desktop/selected_rows.rs`), which keeps the v1 golden parity of the tree parser intact.

## Commits

- d1429bd378 first slice; 9be8e4b32b, 484a7ae799, d353857fc4 review fixes and the halt addendum.

## Verification

- RED before GREEN (implementation stashed, tests kept): 8 host-cua behavior tests failed
  (save panel detail x2, Finder copy x2, selected row, Close and Done confirmation, tag commit), the
  prelude `detail` test failed, and the halt test failed on the round-2 code at "another window's
  read keeps the halt"; all pass after.
- Final head: `cargo test -p goat2-host-cua -p goat2-host-screen -p goat2-host-skills -p goat2-screen-cell`,
  `cargo clippy` on those crates with `--all-targets -D warnings`, `cargo fmt --check`,
  `pnpm check:ratchets`, `pnpm check:parity`, `pnpm check:i18n`, `node scripts/check-discipline.ts`
  (results in the PR).
- Independent review: Codex gpt-6.1-terra (high), four rounds; rounds 1-3 raised P1s on the
  reconfiguration proof and the halt lift, all fixed; round 4: no P0/P1.
- NOT RUN: live macOS Finder/Get Info/token-field session against a real driver (this lane runs on
  Linux; the driver half ships upstream). NOT RUN: `pnpm -r typecheck` (no TypeScript changed).

## Open

- A Finder rename whose driver answer stays ambiguous without a `committed` verdict keeps
  `unknown_outcome` until the upstream driver reports the commit.
