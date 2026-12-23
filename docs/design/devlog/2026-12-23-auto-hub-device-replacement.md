# Auto-Hub device replacement (#7089, PR B)

## Goal

A person who sets up a new computer to replace an old one asks for it once. When the new computer has
joined the fleet, the Hub (the bots and their home) moves to it, stays there when the old computer
comes back, and the person is told when the old computer is no longer needed. An always-on computer
that holds the Hub is never displaced because some other laptop is being replaced.

Work class C4: it moves control of the bots and adds local account routes.

## Baseline & Audit Evidence

Baseline `3c7479401e` (`origin/goat2`), 2026-12-23. Read from code at that commit:

- `crates/goat2-host-bot/src/bot/auto_hub.rs`: `switch_hub` already moves the Hub on a person's confirmation.
  From a computer that does not lead the record it sends `Request::Switch`, which released versions answer.
  `Request` has `deny_unknown_fields`, so a new request kind would fail against them.
- `auto_hub/transfer/migration.rs` `prepare` sets `hub.transfer` with `pin: true`. A pending transfer makes
  `HubState::ready()` false, so `standby::paused` is false and the owner copies its bots to the target even
  with `hub_standby_replication` off. The commit sets `hub.pinned`, and an adoption grant needs an unpinned Hub.
- The coordinator holds `auto_hub.transitions` for the whole of `tick()`, and `switch_local` takes the same lock
  with `try_lock`.
- `WsHost::fleet()` carries the Hub's computer (`controlPlane.homeNodeId`), voters and learners. It does not
  carry `pinned` or `transfer`.
- `goat2-host-bot` reached `goat2-host-mesh` only through `goat2-host-core`.

## Decisions

1. The request is a private file, `device-replacement-intent.json`, owned by `goat2-host-mesh`
   (`device_replacement.rs`): mode 0600, atomic writes, 30 minutes to live. Both the routes (layer 6) and the
   coordinator (layer 6) can use it. `goat2-host-core/src` is unchanged. `goat2-host-bot` now names
   `goat2-host-mesh` (layer 3) directly.
2. The move is the existing confirmed switch. No wire change.
3. The replacement step runs right after `tick()` in the coordinator loop, without the transitions lock. Inside
   `tick()` a new computer that leads the record would refuse its own move every time.
4. The switch is bound to the generation of the Hub whose owner was checked (`switch_hub_from`), so a Hub
   that moved in between refuses it.
5. `expectedPreviousHubNodeId` defaults to `replacingNodeId`. Replacing laptop A therefore never takes the Hub
   from another computer unless the request names that computer. With neither, any owner is accepted.
6. The phase `replicating_copy` is saved before the switch is asked for. A cancellation is then either first,
   and prevents the move, or it sees that a move may be under way and says so. It never aborts that move.
7. `completed` needs an installed Hub on this computer that is pinned. One other case counts: the first shared
   Hub of a fleet can be chosen to be the new computer, and no command pins an owner in place. That is
   complete once the replaced computer is a member of the same record, because only an outsider can bring
   a Hub of its own.
8. `canRetirePrevious` speaks only of `replacingNodeId` and is checked against the live record at every read: the Hub
   is elsewhere, that computer had joined the record, and it does not hold the only vote.
9. The routes are mounted on the local UI router only. Signing out, unbinding or deleting the account
   withdraws the request, because it belongs to the fleet the computer leaves.
10. After 30 minutes no new move starts and the request fails. A move the Hub already accepted is still
    followed to its end in the control record.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/7089-b-auto-hub-device-replacement` | This entry | see the pull request |

## Verification Proofs

Filled in below from runs on this branch.

## Open Gaps

- The window has no button for this yet. That is a separate slice of #7089.
- A move whose copy takes longer than the 30 minutes finishes, but its status then reads `active: false` until
  the phase becomes `completed`.
