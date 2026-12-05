# Lane goat2_browser_preview_card

Branch family `goat2_browser_preview_*`, GOAT-managed worktree on juns-MacBook-Pro. TS-only slices (class C2-C3), self-landed with
`scripts/lane-merge.sh`. Owner report 2026-12-05: the browser preview card in a thread conversation stayed blank; it must
render in the desktop app and on the phone, like GOAT 1.

## Slices and verdicts

| Slice | What | Verdict |
|---|---|---|
| 1+2 desktop card | the card shows the agent's live hosted tab (GOAT 1 `NativeBrowserPicture` lift) and stands beside a tall Details card instead of `maxHeight` 0; small card masked while a person holds the tab | LANDED `ac327959ac8` |
| mask fix | post-merge review P1s: release only on a newly accepted `agent_cursor` frame for exactly that runtime tab, screenshot-only browser cards masked while a tab of their thread is held, hold kept across reload, exact runtime-id cursor match, close clears a hold not shown | LANDED `8ecc56eb262` (review R2 left one P1: both storages refusing the write lost the hold on reload; coordinator landed it as strictly better) |
| mask fail-closed | review R1 found the stored-marker design unsafe across windows and storage errors, so nothing is stored: a window shows a browser page (hosted card, or screenshot-only card of the thread) only after it has itself seen the agent act on that exact tab since it loaded (a second accepted `agent_cursor` frame); a person's hold reaches the other windows over a BroadcastChannel; a reload, new window or first launch masks the cards, with the reason in words, until the agent acts | branch `goat2_browser_preview_mask_failclosed` |
| 3 phone | GOAT 1 mobile streams a floating mini browser from its server browser (`apps/mobile/src/features/browser/ThreadBrowserFloat.tsx:21-141` @ `916b5ccc1b2`); GOAT 2 has no server browser and refuses preview frames to phones (`crates/goat2-host-ws/src/ws/phone.rs` `SubscribePreviewFrames` LocalUiOnly) | OWNER DECISION: allow preview frames on phones, then a Rust+contracts capture/relay slice (full review, Desk A), then the mobile card. Not started |

## Open fix-forward

- P2: after a reload or in a new window the cards stay masked until the agent's next action on the tab; a tab the agent
  no longer acts on stays masked until it is closed. Follow-up (coordinator 2026-12-05, a later Rust slice, not this
  lane): keep the hold on the host side, which already knows who controls a tab, so a reloaded window asks instead of
  masking.
- P1 open after review R2 of `f99e90029e7` (both need that same authoritative host-side ownership): (1) another
  window's hold reaches this window only over a BroadcastChannel; if a message is missed, a window that already saw
  the agent act keeps showing the page (hardened: a window that cannot create the channel, or whose send fails, keeps no
  evidence and stays masked); (2) a hold from another window carries no cursor
  watermark, so an agent frame produced before the hold but delivered after it can unmask the card.
- P2: a hold is released only by a frame the cursor store would accept after the hold's baseline
  (`@goat2/agent-cursor` `acceptsCursorState`). A new run whose cursor the store does not count as newer (same
  generation, the previous cursor never hidden) leaves the tab masked until it is closed or the agent's cursor there is
  hidden and shown again. Fails closed (availability only).
- P2: no test drives a real Electron webview or the surface lifecycle (scroll out of the stack, unmount, hibernation,
  dialogs over the card).
- Existing flake, not from this lane: `PreviewSessionStackSurface.browser.test.tsx` "places the stack at the right inset
  below details..." times out (20 s) in the parallel browser batch while juns-MacBook-Pro is at load 30-40; it passes
  alone (3/3, 2026-12-05). Full browser batches for this lane run on an idle Mac (macbookpro2 or macmini), only
  single-file reruns on juns-MacBook-Pro (coordinator 2026-12-05).

NOT RUN in this lane: the packaged desktop app, a phone, full CI.
