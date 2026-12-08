# Fleet P0-B and P1: detached card links and authoritative thread counters

## Goal
A remote machine's completed cards never vanish from Web, Desktop or Mobile because this host closed its card link
for resource reasons, and every client shows the same Completed, Unread and Failed counts, read from the host that
runs the threads instead of counted from whatever cards a client happens to hold.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at 4440a1830d (2026-12-08). Inferred from reading code at that commit:
- `crates/goat2-host-mesh/src/pen_links/reconcile.rs` closed policy-evicted links (LRU over
  `DEFAULT_MAX_ACTIVE_LINKS` 8, `WORK_GRACE` 120 s, summary demotion, idle eviction) with `RemoteLinks::remove`,
  which removed the machine from `RemoteCards` and published `RemoteEvent::Left`;
  `crates/goat2-host-ws/src/ws/cards_remote.rs` turns `Left` into `cards_reset(machine, thread_missing)`, so every
  client dropped every card of that machine.
- `crates/goat2-fleet/src/work.rs` `WorkCounter` counted only running and attention, with no sequence or epoch.

## Decisions
- Lane brief (owner-approved 3-plane architecture, 2026-12-08): split Detached (policy) from Left (membership).
- `RemoteCards` entries carry an owner token; `detach` keeps cards, generation and remote cursor and publishes
  `reachable: false`; `forget`/`forget_all` purge with `Left`. Forget, trust/rebind, disable, Pen membership
  removal, key rotation and host stop stay purges. Detached machines count toward `MAX_REMOTE_MACHINES`; a full hub
  evicts the longest-detached machine, never an attached one.
- Every hub change publishes its event before the hub lock is released (review r1 P1 2), and `RemoteLinks::detach`
  takes ownership before aborting the link task (review r1 P1 1).
- Counters ride as one optional `ThreadCounters` object (`counters`) on `FleetMachineWork` and
  `FleetMachineSummary`, so a client applies them atomically by `(storeEpoch, counterSeq)`. `storeEpoch` is the
  store's card index epoch (new per store open), so `counterSeq` restarting with a host restart is unambiguous.
- Completed = not live, not archived, last run finished (any outcome); unread and failed are subsets; total counts
  every stored thread; relayed cards never count. Unread is served from UI read state (`bot::attention`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fleet_p0b_p1_detached_and_counters` | fleet P0-B/P1 lane | P0-B + P1 | see the PR head (2026-12-08) |

## Verification Proofs
- `cargo test --locked -p goat2-fleet -p goat2-mesh -p goat2-host-mesh -p goat2-host-ws -p goat2-contracts`: 0 failed.
- 1,000-cycle stress, three layers: `goat2-mesh` `thousand_detach_cycles_lose_no_completed_card_and_publish_no_left`,
  `goat2-host-mesh` `thousand_lru_and_work_grace_evictions_detach_without_losing_a_card_or_a_reset` (real reconcile
  LRU and `WORK_GRACE` evictions), `goat2-host-ws` `thousand_detach_cycles_send_no_cards_reset_and_keep_every_card`
  (wire frames): 0 Left, 0 `cards_reset`, 0 completed cards lost.
- `cargo test --locked -p goat2-host --test fleet_work`: counters over the live fleet feed (running -> completed and
  unread, `mark_read`, monotonic `counterSeq` in one `storeEpoch`).
- `cargo clippy --locked` on the five crates plus `goat2-host-core`, `--all-targets -D warnings`; `cargo fmt --check`;
  `pnpm run check:ratchets`; `node scripts/check-discipline.ts`; `scripts/check-layers.py --manifests`;
  `pnpm --filter @goat2/contracts-rs typecheck`; generated contracts current.
- NOT RUN: `cargo test --workspace` and full CI (CPU discipline: lidge hosts CI runners during the .1 cut); Web/Mobile
  clients do not read `counters` yet; GOAT 1 comparison source unavailable to the reviewer.

## Open Gaps
- Clients still count loaded cards; switching the rail, launcher and mobile list to `counters` is the next phase.
- Detached machines keep their cards until forgotten or evicted by the machine cap; no time-based expiry.
