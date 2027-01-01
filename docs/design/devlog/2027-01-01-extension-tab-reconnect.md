# Extension tab reconnect and restored windows

Base: `goat2` at `aee688e6c9e`. Branch: `fix/browser-collab-l2-select-and-restore`.

## Problems

1. `screen.tab({ tabId })` on a tab held through the Chrome extension (Chrome or Aside) answered `unsupported_op`.
   `SelectTab` carries a tab id and no tab reference, and `screen/engines/chrome.rs` only routed by reference.
2. Clicks stayed refused with `unpainted_tab` after a minimized window was restored. The extension sent no window state
   changes, and `direct_cdp/paint_guard.rs` refused on the recorded state.

## Decisions

- `SelectTab` goes to the profile's existing `DirectCdpTabPort`, whose `select_tab` looks only at tabs of the same thread
  and never activates a tab or window.
- A URL that no longer matches answers `stale_tab_mention`. With `tab_closed` the router would forget a tab that is open.
- Before it refuses a minimized tab, the host reads `list_tabs` once, for at most 2 seconds. This also works with an
  extension that does not report window changes. An answer overtaken by a `tab.updated` event is not applied.
- The extension listens to `windows.onBoundsChanged` and `windows.onFocusChanged` and reports a tracked tab only when its
  window went to or came back from minimized. A frame that could not be sent does not count as reported.

## Proof

- `screen/engines/chrome_reconnect_tests.rs` runs both cases through the router and the real bridge socket. Both cases
  failed on the base sources and pass with the fix.
- `tabLifecycle.test.ts` and `browserTargets.test.ts` cover the reporting, a lost frame and the listener wiring.
- `cargo test -p goat2-host-screen --lib`: 1243 passed, 190 failed. The same 190 tests fail on the base sources on the
  same Linux machine. 187 of them name its AppArmor block on the browser sandbox.

NOT RUN: a live check with a real Chrome or Aside window.
NOT RUN: macOS and Windows.
NOT RUN: a test for a `list_tabs` answer overtaken by an event.
