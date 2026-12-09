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

- C1: in build.
