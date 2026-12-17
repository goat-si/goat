# Browser tab close reaches the host and every client

## Goal

When a person closes a Browser tab in the right panel (the tab's x, Cmd+W, close others / to the right / all), the
real browser tab closes on the machine that holds it. The agent's `screen.discover()` / `list_tabs` no longer
lists it, and every client of that host (other desktop and web windows, paired phones) drops it at once: no
"One tab open" button and no floating browser card on the phone.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `ef62e52a1f` (2026-12-17).

- Reported (owner, IMG_3429): after closing a browser panel tab on web/desktop, the agent still saw the tab and the
  phone still showed "One tab open" with its floating card; only the agent's own `tab.close()` removed it.
- Inferred from code at the baseline:
  - A panel close only removes the surface (`apps/web/src/terminal/terminalSurfaceClose.ts`, store closeSurface).
  - Local thread with the desktop bridge: the unmounted guest's lease release calls the bridge `closeTab`
    (`apps/web/src/browser/desktopTabLifetime.ts` release), so the desktop's AutomationPorts emits the closed state
    and the relay publishes `browser_tab_owner` `closed: true`. Covered by `V1BrowserTab.browser.test.tsx`.
  - Remote machine threads (any window) and the host's own threads in a window without the bridge (hosted web) show
    the tab through `RemoteBrowserLiveView` (`apps/web/src/browser/V1BrowserTab.tsx`). Nothing was sent to the
    host on close: `ClientFrame` had no frame that closes a browser tab, so the relay or headless tab stayed open.
  - Phones count the thread's tabs from `browser_tab_owner` records (`apps/mobile/src/state/preview.ts`
    useThreadServerBrowserTabCount, `ThreadBrowserFloat.tsx`), which come from the desktop relay only.
  - The panel and the agent's cells name a desktop tab by its bare id (supervisor `clean_tab_id`,
    `remoteBrowserTabs.ts`); the relay names it by its runtime id `["env","thread",epoch,"<bare>"]`
    (desktop `runtimeTabIdFor`).

## Decisions

- New client frame `live_view_close_tab {reqId, clientRequestId, threadId, machine?, tabId}` (public wire contract,
  C4). It is live-view routed like `live_view_navigate`: no `client_request_id()`, not through
  `host.command_from_connection`.
- Host close in the browser live-frames hub (`crates/goat2-host-screen/src/screen/live_control/close.rs`):
  - resolves the tab within the thread by exact or bare id (`FallbackTabPort::resolve_closable_tab`), then locks
    the resolved tab's `tab_op_lock` after queued releases;
  - checks the caller's access (a phone's or peer's live control ticket) and the remote pause again after every wait
    and before every send;
  - ends every live-view takeover of the tab first (holders hear it, the browser gets `HumanReleaseControl`),
    because a held tab refuses Close; a person at the desktop itself keeps it (`user_in_control`). All live
    viewers are the same owner and the tab ends for everyone, so other viewers' takeovers end too;
  - sends Close (one retry on a stale generation), then forgets the tab and marks its viewers' frames gone;
  - answers ok when the tab is already gone, and an error (the tab stays open) when the browser refuses or the tab
    is known on an unreachable browser (a detached desktop's relay records, a stopped headless browser).
- Phones need `orchestration:operate` plus live control access and a mobile live view mode that is not off.
  Other machines go over `/mesh/rpc` (`UiThreadPanel` allowlist, mutating panel frame,
  `validate_peer_thread_cwd` Write, live control access, remote pause).
- Web: the panel's close actions report closed tabs (`terminalSurfaceCloses` onClosed); host-served Browser tabs
  are closed with `liveViewCloseTab` one at a time per window (`apps/web/src/browser/hostBrowserTabClose.ts`).
  A refusal puts the tab back with the host's reason, unless the host already reported it closed. Agent and idle
  closes (`closeWithoutReopenRecord`) send nothing.
- A `browser_tab_owner` closed record (runtime id, normalized to the bare id) removes a host-served Browser tab
  from other windows' panels of that host.
- Mobile needs no change: the relay's closed owner record already drops the tab count and the floating card.
- Review round 1 (Astra 6.3 high/default: 1 P0, 5 P1, 2 P2). Fixed: the P0 (access rechecked after waits) and the
  P1s for bare vs runtime ids, the takeover blocking Close, concurrent bulk closes, the detached relay false
  "already gone", plus the late-refusal P2. Scoped: the P1 that owner records do not cross machines (Open Gaps).
- Review round 2 (1 P0, 2 P1; owner propagation accepted as a nonblocking P2), fixed:
  - P0: the caller's own grant is read while the close runs: a phone's `scope_check("orchestration:operate")`
    (paired, admitted, scope held), a peer's `ControlThreads` allow guard (required) plus its live ticket taken before
    the async thread check. The Close send races that grant (`send_while_allowed`, 20 ms): a relay request not yet
    written is dropped and its write gate never writes it; a backend op still waiting never starts.
  - P1: a release another path queued after the first drain (a viewer that unsubscribed) is drained under the same
    tab lock right after the takeovers end, before Close.
  - P1: the panel's close actions report only the tabs the store really removed (a close others whose anchor tab is
    already gone closes nothing on the host).
  - P2: queued closes register before they wait, so a tab its host reports closed meanwhile is never sent or
    restored; viewers match a desktop tab by its runtime or bare id.
- Round 3 is a verification round beyond the repository's two-round rule: the owner's brief for this lane requires
  0 P0 / 0 P1 before the push, and the owner's instruction wins.
- Review round 3 (1 P0, 1 P1; both round-2 P1s resolved), fixed:
  - P0: the grant now reaches the backend's own admission point. A close's send runs in an
    `screen::admission` scope: the relay records the grant on the pending request and `WriteGate::admit`
    refuses (`not_authorized`) under the relay lock once it ended; the headless browser checks it after the
    tab's op lock, right before `close_tab_checked`.
  - P1: no cancellation after admission any more (the 20 ms poll is gone): a close a browser admitted always
    finishes, its headless context cleanup included.
- Review round 4 (0 P0, 1 P1; round-3 items resolved), fixed: the fallback port applies the browser policy
  before each send, and on an older desktop that cannot enforce it the host closes every agent tab itself. That
  step now runs as the host's own work (`admission::host_owned`), so those closes never inherit, and are never
  refused for, the grant of the viewer whose close happened to run it. Test
  `the_hosts_own_policy_closes_are_never_held_to_a_viewers_grant` (real relay without blocked-hosts support,
  tabs of two threads, viewer revoked while the teardown waits at the writer: both host closes are written;
  fail-first: fails without `host_owned`; 20 consecutive passes).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/6f25afef` | browser tab close lead | contract, host, client, web | see PR (2026-12-17) |

## Verification Proofs

On the branch over `ef62e52a1f`:

- `cargo test -p goat2-contracts`: the close frame round-trips, bad frames fail serde and the schema, and the
  generated artifacts are current.
- `cargo test -p goat2-host-ws --lib live_view_close_tab` -> 4 passed. The WS close by bare id reaches the relay
  with the runtime tab ref, and the other subscribed client hears `closed: true`. `list_tabs` and the owner
  table drop the tab. A refusal keeps the tab; a detached desktop and a host without a live view answer
  `not_available`.
- `cargo test -p goat2-host-screen --lib live_control::tests::close_tab` -> 10 passed. Covers the takeover
  released before Close, a release queued inside the locked close (fail-first: fails without the second drain),
  stale-generation retry, unreachable browser, remote pause, access lost while waiting for the tab, a real
  `TabRelay` whose writer reaches a revoked close at once (the real `WriteGate::admit` refuses it; fail-first:
  fails without the grant on the pending request), and a close the desktop admitted that finishes after the
  grant ends.
- `GOAT2_BROWSER_HELPER_SANDBOX=0 cargo test -p goat2-host-screen` (this Ubuntu host restricts unprivileged user
  namespaces, so Chromium needs the documented sandbox opt-out): the whole suite passes against real headless
  Chromium, including `a_close_whose_live_grant_ended_never_starts_and_the_tab_stays_open` (fail-first: fails
  without the admission check after the tab lock). Without the opt-out the 55 real-Chrome tests fail here on the
  base commit as well.
- `cargo test -p goat2-host --lib phone_` -> 10 passed. The phone sends the close and hears the closed owner record;
  a phone that loses `orchestration:operate` while its Close waits unwritten at the desktop is refused at the
  desktop writer the moment it runs, then hears `not_allowed` (fail-first: without the phone grant the test
  fails).
- `vitest --project browser src/browser/HostBrowserTabClose.browser.test.tsx` -> 4 passed. The real x and Cmd+W
  send `{threadId, machine, tabId}`; a refusal restores the tab with the reason; three quick closes go one at a
  time.
- `vitest --project unit src/browser/hostBrowserTabClose.test.ts` -> 7 passed (hosted web, multi-tab closes,
  owner-closed by runtime id, late refusal after a reported close, a no-op close others, a queued close confirmed
  meanwhile).
- Fail-first (round 1 tree): with the host close short-circuited and the panel hook removed, 2 of the WS tests and
  3 of the browser tests failed.

## Open Gaps

- Owner records do not cross machines: peer thread feeds turn the owner feed off, and the client drops
  machine-tagged owner frames. Closing a remote thread's tab in one window therefore does not remove it from another
  window's panel; that panel's live view shows the tab closed once its frames say so. Phones paired to the thread's
  own host are not affected.
- Cmd+W before the right panel registered its closer (the `rightPanelControls.ts` fallback) drops a Browser tab
  without the host close (review P2, fix forward).
- The headless (direct_cdp) browser publishes no owner records. Phones never listed headless tabs, and other
  windows see a closed headless tab through its live view.
- Mobile has no close control for a host browser tab; the client frame and host path are ready for one.
