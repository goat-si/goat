# Lane goat2_p6_health_ui: disk warning, storage cleanup UI path, needs-you notifications

Scope: PRD part6 done condition 7 and the badge / notification half of 8, plus the health page's disk warning, storage
cleanup (UI path) and notifications sections. GOAT 1 reference: `~/Developer/goat` at `916b5ccc1b`. The updater,
version skew and the rail Update control belong to another lane and are not touched here.

## Audit (origin/goat2 `9cce85520`, 2026-12-05)

| # | Item | Verdict | Evidence on origin/goat2 | What is left |
|---|---|---|---|---|
| a1 | Warn once per rise in disk level (low, critical), stored per machine, retried when nobody saw it | LANDED | `42d47691f` mounts the lifted v1 `DiskPressureNotificationCoordinator.tsx` (v1 :19-90) at the app root on `host_status.disk`; `diskPressureNotifications.browser.test.tsx` (rise once, critical again once) | none |
| a2 | In-app toast when focused, OS notification otherwise; "Free up space" opens Settings > Storage | LANDED | same coordinator (v1 :67-90); test clicks the action and sees `/settings/storage` | none |
| a3 | Only asked when the server reports disk support | LANDED | `capabilities.storageUsage` gate (v1 :35); the 1NEM-1 scene (no disk) shows nothing | none |
| a4 | Warning text in all 9 languages | PARTIAL -> slice 1 | title, body and button are English string concatenation (as in v1, which had no translation) | web catalog keys in 9 locales |
| a5 | Low / critical thresholds | LANDED (host) | `goat2-host-kit/src/pressure.rs`: elevated <= 50 GiB or 15 %, critical <= 15 GiB or 5 % | none in this lane |
| a6 | Other machines' disk rises warned once on this device, "Free up space" opens Storage for that machine | BLOCKED-on-host | the rail already shows another machine's critical disk from the fleet feed (`36a72822b`), but Settings > Storage reads only this machine's host; no per-machine storage report over the mesh | host: storage report for a remote machine (see Desk A ask below) |
| b1 | Settings > Storage shows finished worktrees that can be removed | LANDED | `572586b29`, `aec1d1e38`: worktree rules, cleanup preview and run (`run_storage_cleanup`, c537), snapshot before removal | none |
| b2 | Settings > Storage shows build output and old runtimes that can be removed | BLOCKED-on-host | `apps/web/src/v1/seam/goat2/diskUsage.ts`: `storageScan: false`, scan and clean are "not available in GOAT 2"; no host storage scan (v1 `storageScan.ts` :377, :429, :453, :580, :672) | host: storage scan RPC |
| b3 | Removal only after a person approves with a 1-hour approval token | BLOCKED-on-host | no approval token / plan hash in contracts or host (v1 `StorageConsent.ts` :32, :52, :75, :104) | host: storage clean with consent token, `needs_human` to dock and inbox |
| b4 | Thread folders (`~/.goat2/threads/`) shown at most, never offered for removal | BLOCKED-on-host | no scan reports thread folder sizes | host: scan reports them read-only |
| c1 | One OS notification when a needs-you item appears | LANDED | P5-N `apps/web/src/notifications/coordinator.ts` (v1 `ThreadNotificationCoordinator.tsx` :396-587), `notifications.test.ts` | none |
| c2 | Dock / taskbar badge = inbox count, 9+ cap, Windows overlay | LANDED | `notifications/badge.ts` (v1 `threadNotifications.ts` :42-82), `needsYouBadge.ts` (cards' open asks + resends, the bell's rule), desktop `main.ts` SET_NOTIFICATION_BADGE (`setOverlayIcon` on Windows, `setBadgeCount` elsewhere) | known edge, kept: past 200 waiting threads the rail inbox lists fewer than the badge counts (InboxBridge cap), and before every waiting thread loads the rail counts threads |
| c3 | Resolving a request on one device clears the OS notification on the other devices | PARTIAL -> slice 2 | banners close only on window focus or mode change; an ask answered elsewhere leaves its banner up | slice 2: close a needs-you banner when the card says its asks closed (cards already reach every device: local host, relayed machine cards); a phone (push) needs the host event below |
| c4 | Deterministic tag `goat2-req:<requestId>` (short hash on Windows); late arrivals for closed requests never notify | PARTIAL / BLOCKED-on-host | late arrivals: a card that arrives with the ask already closed never notifies (gate keeps it quiet; guard test in slice 2). The tag: cards carry ask counts and the newest ask's kind and summary, no request id, so the tag stays per thread (v1 `threadNotifications.ts` :28-37 hash) | host: request id on the card's open asks, or a `request.closed` / `notification.dismissed` broadcast (Desk A ask) |

## Slices

| Slice | What | Status |
|---|---|---|
| 1 | Disk warning title, body and "Free up space" in 9 languages (a4) | LANDED `30acb80261c` (light check APPROVE @ b02bc3d7c) |
| 2 | A needs-you OS banner closes when its asks close on any device; closed requests never notify (c3, c4 late arrivals) | LANDED `30acb80261c` (same light check) |
| 2b | Fix forward of light check P2 1: banners closed by focus, a click, a mode change or a newer banner are forgotten; at most 8 kept per thread | fix-forward, no review (owner review rules) |

## BLOCKED-on-host (sent to Desk A)

1. Storage scan + clean with consent (b2-b4): a host scan listing removable build output, old runtimes, missing
   registrations and orphaned folders (v1 `storageScan.ts`), thread folder sizes read-only, and a clean call that issues a
   one-hour approval token over a plan hash and rejects a stale plan (v1 `StorageConsent.ts`). Then the UI flips
   `storageScan` on and wires `scanStorage` / `cleanUpStorageItems` in `diskUsage.ts`.
2. Remote machine storage (a6): the same report for another mesh machine, so "Free up space" for that machine's warning
   opens its Storage page.
3. Request identity for notifications (c4): each open ask's request id on the card (bounded), or a host broadcast
   `request.closed { requestId }` over the Part 4 mesh and the push channel, so every OS notification can carry
   `goat2-req:<requestId>` and a phone can drop its push when the request closes elsewhere.


## Open P2 (fix forward, not this lane's change)

- Light check P2 2 on b02bc3d7c: the notification coordinator keys threads by the bare card id (`previous`, gates, tags,
  banners), while the client keys relayed cards by `threadKey(id, machine)` (`apps/web/src/host/client.ts`). Two
  threads with the same id on different machines would share one entry, so one machine's ask closing could close the
  other's banner. Predates this lane (P5-N); needs the machine-scoped key throughout the coordinator and its tests. c1
  and c3 hold for distinct thread ids.
