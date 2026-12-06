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
| host-side tab hold | host-owned per-tab sequence, local subscription replay and stream, desktop takeover and web card mask | IMPLEMENTED on `goat2_browser_preview_host_hold`; screenshot-only cards remain masked because desktop reattach does not prove a complete tab inventory; independent C4 review and delivery gates pending |
| 3 phone | GOAT 1 mobile streams a floating mini browser from its server browser (`apps/mobile/src/features/browser/ThreadBrowserFloat.tsx:21-141` @ `916b5ccc1b2`); GOAT 2 displays the placeholder, cursor and engine/machine pill after owner replay, without pixels or navigation metadata | host LANDED `fc78006e326` (Desk B train 45); mobile `goat2_browser_preview_phone` self-lands on top; remote-machine tabs stay masked; title/URL stay off until frame-complete secret collection (below) |

Round 2 fix: expanded hosted cards also mask all human and unknown ownership. Desktop input events carry no window
identity, so no window can safely infer that a person's hold is its own. Screenshot-only cards remain masked until
the host can prove a complete desktop tab inventory. A host-lifetime owner epoch distinguishes reconnects from
restarts; a local hold is released only after a newer person record and then a newer agent record received after input
goes idle.

Fresh review fix: browser cards use a globe whenever their live hosted webview cannot be shown or the card is stopped;
they never use a screen-run image as a browser fallback. Relay sink failures fence owners to unknown, including cancel
and permission-guide close writes. Closed tabs leave the live-owner capacity, while a live-tab overflow stays fenced.

Follow-up: each new human-input episode sends a fresh ownership report. The host sequences every human report, and
each window waits for a person record newer than its own episode baseline before a later post-idle agent record can
release the hold. State-only updates during sticky human control remain local; generation changes and closes still
reach the host. A controllerless event from an older desktop remains unknown rather than establishing ownership.

Owner-lag fix-forward (`goat2_browser_preview_owner_lag`): an owner broadcast lag or subscription queue pressure sends
an owner-only fence and then uses the existing thread replay path. The existing `owner_stream_lagged` error clears
owner evidence and temporarily marks the subscription as errored; the replay clears that error and restores the current
owner snapshot and its epoch before normal live delivery resumes. Older clients also understand the existing fence.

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

## Next slice: host-side tab hold (`goat2_browser_preview_host_hold`, C4: contracts + screen relay + desktop + web)

Goal (coordinator 2026-12-05): the host records per desktop browser tab who controls it, and every window reads that
instead of inferring it, so the two P1s left open in `9cce85520b2` (missed cross-window message; no cursor watermark on a
forwarded hold) and the reload masking go away. A window that cannot reach the host stays masked.

Surfaces it walks:
1. Desktop (`apps/desktop/src/preview/automation`): today an agent tab's `controller` is only ever set to "agent"
   (`AutomationActions.ts` claim); a person's input lives only in the renderer's tab state (`Input.ts` "human" for
   750 ms). The automation port's tab-store subscriber sets the agent tab's controller to "human" on a "human" state
   (sticky) and emits a `state` event with it (the `ScreenTabEvent.controller` the host already accepts). Claim refuses
   only while the person's input is recent (the live tab state is "human"), then sets "agent" and emits; an active lease
   ends on "human" as today.
2. Host (`goat2-host-screen` relay + `goat2-host-ws`): `TabRelay::event` keeps the controller of each (thread key, tab id)
   with a host-wide monotonic owner sequence (bumped on every change of controller or generation, and on close), latest
   only, bounded like the existing tab table. Thread subscriptions get it like agent cursors: after the snapshot, the
   current owner of each live tab of the thread, then every change. A relay detach (desktop gone) or a host restart
   marks owners unknown (frame with owner "unknown"), never "agent".
3. Contracts (`goat2-contracts`): new HostFrame `browser_tab_owner { machine?, subId, threadId, tabId (runtime tab id),
   generation, owner: person | agent | unknown, sequence }` (open enum, live only, never logged); ts-rs bindings,
   fixtures, schema, phone policy (local UI only, same as preview frames), client-runtime HOST_TYPE_FLAGS.
4. Web (`apps/web`): HostClient delivers the frames per thread and forgets them on disconnect/resubscribe;
   `personHold.ts` shows a hosted tab's page only while the host says "agent" for exactly that runtime tab id at a
   sequence newer than any "person" it saw, and a screenshot-only card of a thread only when the host says no tab of
   the thread is "person"/"unknown" and the thread subscription is caught up; no connection or no record = masked
   ("unknown" reason). The renderer's own "human" input masks at once (latency) until the host's newer record. The
   BroadcastChannel and the cursor-evidence rules are removed.
5. Back out: a host without the frame (older host, remote machine threads) gives no records, so cards stay masked as
   today's fail-closed behaviour; no persisted state, no migration.

Verification floor: red-first tests at each boundary (desktop automation port unit test: human takeover emits
controller "human" and claim after idle emits "agent"; relay unit test: owner sequence and unknown on detach;
ws test: thread subscription replays and streams owners; contracts round-trip/fixture tests; web screen test: card
masked until the host says agent, a second window's card follows the host, reload shows at once when the host says
agent), `cargo test -p goat2-contracts -p goat2-host-screen -p goat2-host-ws`, clippy, `pnpm -r typecheck`,
`pnpm check:ratchets`, v1-lift. Full independent review (computer-use/screen class), max two rounds, READY to Desk A.

## Next slice: phone browser metadata (`goat2_browser_preview_phone_host` + `goat2_browser_preview_phone`)

Coordinator decision (b), R2/R3 privacy findings: title and URL owner metadata are disabled at the desktop and the
host advertises no metadata capability. R2 found cookie-read failure could silently omit secrets; R3 found cross-origin
and out-of-process child frames were omitted and cookies covered only the top URL. A later lane must collect secrets
from all frames, including cross-origin/OOPIF, and cookies for every origin, and fail closed on any incomplete source
before title or URL metadata can be re-enabled. Owner records, replay, pill and cursor remain available.

The phone shows a card after the host reports a tab or a browser work-log entry identifies browser activity. Work-log
evidence can only make an unknown placeholder visible; it never establishes ownership or reveals tab metadata. A
previously observed tab remains masked through disconnect even if no work-log entry is available.

The host also discards any owner title/URL supplied by a desktop and omits both from live and replay frames.
The additive wire fields remain for compatibility and are not populated by the host.

On the phone, show the browser placeholder, cursor and engine/machine pill for an agent-owned tab once its owner
replay has completed. Title and address remain unavailable under decision (b) above. Person, unknown, missing records,
older hosts and disconnection stay masked; no pixels are sent. Remote-machine tabs stay masked.

The host slice wires local phone thread subscriptions; optional bounded metadata fields remain in the wire contract
but the desktop does not populate them. Verify desktop reporting, relay and phone WebSocket
boundaries, contract/schema/fixtures, denial paths and disconnect/replay. The mobile slice connects the existing
GOAT 2 session to a thread-scoped owner projection and renders the phone card with fail-closed state and translated
copy; test replay barrier, stale sequences, person/unknown, lost connection and the pill. No simulator.
