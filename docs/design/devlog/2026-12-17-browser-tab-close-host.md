# Browser tab close reaches the host and every client

## Goal

When a person closes a Browser tab in the right panel (the tab's x, Cmd+W, close others / to the right / all), the
real browser tab closes on the machine that holds it. The agent's `screen.discover()` / `list_tabs` no longer lists
it, and every subscribed client (other desktop and web windows, paired phones) drops it at once: no "One tab open"
button and no floating browser card on the phone.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `ef62e52a1f` (2026-12-17).

- Reported (owner, IMG_3429): after closing a browser panel tab on web/desktop, the agent still saw the tab and the
  phone still showed "One tab open" with its floating card; only the agent's own `tab.close()` removed it.
- Inferred from code at the baseline:
  - A panel close only removes the surface (`apps/web/src/terminal/terminalSurfaceClose.ts`, store closeSurface).
  - Local thread with the desktop bridge: the unmounted guest's lease release calls the bridge `closeTab`
    (`apps/web/src/browser/desktopTabLifetime.ts` release), so the desktop's AutomationPorts emits the closed state,
    and the relay publishes `browser_tab_owner` `closed: true`. Covered by `V1BrowserTab.browser.test.tsx`.
  - Remote machine threads (any window) and the host's own threads in a window without the bridge (hosted web) show
    the tab through `RemoteBrowserLiveView` (`apps/web/src/browser/V1BrowserTab.tsx`). Nothing was sent to the
    host on close: `ClientFrame` had no frame that closes a browser tab. The relay or headless tab stayed open.
    `RemoteBrowserTab.test.tsx` pinned that a closed remote tab is only not re-added locally.
  - Phones count the thread's tabs from `browser_tab_owner` records (`apps/mobile/src/state/preview.ts`
    useThreadServerBrowserTabCount, `ThreadBrowserFloat.tsx`), which come from the desktop relay only.

## Decisions

- New client frame `live_view_close_tab {reqId, clientRequestId, threadId, machine?, tabId}` (public wire contract,
  C4). It is live-view routed like `live_view_navigate`, so it carries no `client_request_id()` and does not go
  through `host.command_from_connection`.
- Host close lives in the browser live-frames hub (`crates/goat2-host-screen/src/screen/live_control/close.rs`).
  It resolves the tab through the same `FallbackTabPort` the live view uses (desktop relay or headless direct_cdp),
  takes the tab's `tab_op_lock` after queued releases, sends `Close`, retries once on a stale generation,
  revokes control leases and marks the tab's viewers gone. A tab that is already gone answers ok. A tab known on a
  browser that is unreachable now, or any refusal, answers an error, and the tab stays open.
- Phones need `orchestration:operate` plus live control access, as for navigation, and a mobile live view mode that is
  not off. Other machines go over `/mesh/rpc` (`UiThreadPanel` allowlist, a mutating panel frame) with live control
  access and the person's remote Pause.
- Web: the panel's close actions report closed tabs (`terminalSurfaceCloses` onClosed). Host-served Browser tabs are
  sent with `liveViewCloseTab` (`apps/web/src/browser/hostBrowserTabClose.ts`). A failed close puts the tab back
  and shows the host's reason. Agent/idle closes go through `closeWithoutReopenRecord` and send nothing.
- A `browser_tab_owner` closed record removes a host-served Browser tab from other windows' panels.
- Mobile needs no change: the relay's closed owner record already drops the tab count and the floating card.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/6f25afef` | browser tab close lead | contract, host, client, web | see PR (2026-12-17) |

## Verification Proofs

On the working tree over `ef62e52a1f`:

- `cargo test -p goat2-contracts` (preview_frames_contract with the close frame, generated artifacts current).
- `cargo test -p goat2-host-ws --lib live_view_close_tab` -> 3 passed (WS close reaches the relay with the exact tab
  ref, the other subscribed client hears `closed: true`, `list_tabs` and the owner table drop the tab; a refusal
  keeps it; no live view refuses).
- `cargo test -p goat2-host-screen --lib live_control::tests` -> 18 passed (4 new close cases).
- `cargo test -p goat2-host --lib phone_closes_a_browser_tab` (phone sends the close and hears the closed record).
- `vitest --project browser src/browser/HostBrowserTabClose.browser.test.tsx` -> 4 passed (real x and Cmd+W send
  `{threadId, machine, tabId}`; refusal restores the tab with the reason; owner-closed removes it).
- `vitest --project unit src/browser/hostBrowserTabClose.test.ts` -> 3 passed (hosted web, multi-tab closes).

## Open Gaps

- The headless (direct_cdp) browser publishes no owner records, so another window learns of a headless tab close
  only through its live view showing the tab gone. Phones never listed headless tabs.
- Mobile has no close control for a host browser tab; the client frame and host path are ready for one.
