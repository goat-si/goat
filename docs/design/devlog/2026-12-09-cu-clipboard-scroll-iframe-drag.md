# 2026-12-09 Computer use: same-cell clipboard paste, browser scroll, loopback iframes, HTML5 drag

Branch `fix/v21-browser-and-cua-clipboard`, base `origin/goat2` @ `d69c5333a3d`.

## Plan (wiring, four layers)

| Item | Driver / core | Wire / contract | Agent / UI entry | Defaults / skills / proof |
|---|---|---|---|---|
| C1 clipboard | `crates/goat2-host-cua/src/cua/desktop/clipboard_owner.rs` (counter read, per-cell ownership) | `GuardInput.clipboard_owned_by_cell`, `Admission.copies_clipboard` / `pastes_cell_clipboard`; dispatch re-check in `engine/gate.rs` `send_input_raw` | `screen.app()` `press("cmd+v")`, `menu(["Edit","Paste"])`, Paste menu item click | strict guards stay on; paste refused unless the cell's own copy moved the counter by one and nothing wrote since |
| C2 scroll | `apps/desktop/src/screen/ScreenTabOps.ts` scroll | `tab.scroll({deltaY})` result unchanged | `screen.tab()` scroll | unit tests in `ScreenTabOps.test.ts` |
| C3a loopback iframe | `apps/desktop/src/preview/BrowserPermissions.ts` | `local-network-access` request/check handlers | `screen.tab()` on loopback pages | allow only loopback -> loopback; missing destination denied |
| C3b HTML5 drag | `AutomationDomHelpers.ts` probe, `ScreenTabDrag.ts` | CDP DOM inspection, no page-world getters | `screen.tab()` drag | adversarial getter test, dragstart/drop test |
| C4 concurrency | `apps/desktop/src/preview/Input.ts` | `user_in_control` | browser + desktop CUA in parallel | evidence or focused test |

## Audit (pre-build)

Constraints taken from the pre-build audit: a bare counter compare is racy, so ownership needs an exact
+1 move across the copy, a fresh read at admission and a re-read right before the driver call; loopback
grants check the destination, never only the requester; the drag probe keeps `throwOnSideEffect`.

## Progress

- C1 (d83c6559011): `crates/goat2-host-cua/src/cua/desktop/clipboard_owner.rs` reads only the clipboard change counter
  (macOS `NSPasteboard.changeCount`; other platforms answer none, so paste stays refused there). A copy or cut the
  cell sends owns the counter only when it moved by exactly one; `engine/input.rs` and `engine/launch.rs` observe the
  counter before admission, and `engine/gate.rs` re-reads it right before the driver call. Batched key presses that
  copy or paste fall back to one call at a time. Engine test `paste_is_admitted_only_on_the_cells_own_unchanged_copy`
  covers no copy, no-op copy, own copy (chord and menu), another cell, an outside write, an outside write between
  admission and dispatch, and a copy racing an outside write; red without the dispatch re-check.
  Residual: the target app reads the clipboard when it handles the paste, after the last check (OS event latency).
- C2 (fa03e763c82): the scroll handler read the page offset right after the wheel ack; a smooth wheel had not moved
  yet and a wheel over an inner container never moves the window, so the `scrollBy` fallback stacked on the wheel
  (about twice the distance). It now polls the window and the scrollable container under the point
  (`scrollOffsetsAtPointViaCdp`) until they settle and falls back only when nothing moved. Red on the old code.
- C3b (573fceea397): the drag probe evaluated `elementFromPoint` in the page world with `throwOnSideEffect`, which
  refuses DOM operations, so it answered unavailable. It now runs in an isolated world (page getters never run) and
  walks open shadow roots; the synthetic drag finds source and target the same way. Red on the old code.
- C3a: no code change to the permission grant. `net::ERR_BLOCKED_BY_CLIENT` is the agent egress guard
  (`apps/desktop/src/preview/automation/egressGuard.ts` `checkLoopbackTarget`) cancelling a loopback subrequest whose
  origin differs from the tab's authorized loopback origin; `egressGuard.test.ts` pins that block with the host's own
  port as the example. Electron's permission details name no destination, so `local-network-access` stays denied
  (test added). Allowing cross-origin loopback frames needs an owner decision.
- C4: no leak. `apps/desktop/src/preview/Input.ts` marks a tab human only from trusted `pointerdown`/`keydown`/
  composition events the guest page reports (`guestPreload.cts`); focus and blur never count. Desktop computer-use
  input reaches it only when an OS event lands in the GOAT window, which should stay visible.

NOT RUN: live macOS Electron measurement of window and container scroll distance, loopback frames and HTML5 drag (Electron renderers could not start from the shell used for this work).
