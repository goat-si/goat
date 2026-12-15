# Bot Home feedback and delivery

The earlier first-bots and continuity records describe the initial local checkpoints. This branch carries those changes from `513c82f480f` through `39db0d9b7f1`, plus the follow-up at `d1d86eff777`. The goal is a steady usable roster while credentials and the full live answer are checked.

## Changes

- Three renders with equivalent visible rows now prepare avatar data and serialize the native model once in the mounted test. The event handlers still update. A retained photo is scoped to a continuously visible request and the same session. A late previous request cannot paint into a new session, even with the same path.
- The grid receives the column width from the workspace. The placeholder follows the wrapping, type scale, solo subtitle, unpin and row geometry, with only layout counts held while ownership is unknown. Ordinary short refreshes do not flash an action. A longer display-only refresh gets separate live feedback after 200 ms. A known paired Home that still has no response offers management after eight seconds. Explicit retries and errors remain immediately reachable.
- An eligible replacement session can revalidate its own unchanged query once. A prior settlement never grants a new action. No delayed tap is replayed into a different conversation. The case observed during test pairing needed a manual retry before these changes. The test reproduces a sufficient condition, not the exact cause on a particular device.
- The visible header artwork stays compact inside larger controls. Pin, unpin and row targets no longer compete at their boundaries. The main action, avatar and pinned ordering remain in place. Busy and attention labels now use the nine mobile catalogs.

GOAT 1 `bd37d35b333` used the roster callbacks in `MobileBotRosterView.tsx` lines 87–99 and checked read access at dispatch in `MobileBotRosterPanel.tsx` lines 85–97. The native projection fixes are specific to GOAT 2. Design references include [Apple loading](https://developer.apple.com/design/human-interface-guidelines/loading), [Android accessibility](https://developer.android.com/guide/topics/ui/accessibility/apps) and [React memoization](https://react.dev/reference/react/memo).

## Verification before publication

The timer, first-paint and recovery cases reproduced three failures on the previous screen. Five focused suites passed 95 checks. The first broader run found a missing window-dimensions export in a React Native test double. With the mock aligned to the native API all six tests in that file passed. The two package typechecks, parity, ratchets, layers, i18n, scoped lint, discipline and diff checks passed. The native workers reported 219 iOS harness checks and 15 Android tests, including target edges and the gap between actions. The native model, header and revalidation workers reported passing regressions for equivalent renders, replacement sessions with the same photo path, toolbar hit areas and a single reread after reconnect.

A separate existing risk remains in the presence reporter. If the initial device identity read never resolves, subsequent activity reports can wait behind it. The Pen-only path skips that read. No change here to platform permissions, keyboard policy or the socket recovery mechanism.

NOT RUN: physical devices, production distribution, TestFlight upload or a controlled end-to-end speed comparison. See the PR for the paired Release simulator proof and CI on the submitted head.
