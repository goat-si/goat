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
7. While a request is active, the new computer offers no history of its own when the first shared Hub is
   chosen (`replacement::offered_rank`). Otherwise one newer message typed on it makes its empty Hub win, and
   the old computer joins with its bots left on its disk. Its own first chats stay archived on it, as for any
   computer that joins a fleet. A computer that already joined keeps its real rank.
8. `completed` needs an installed Hub on this computer that a move pinned. If it owns the shared Hub without
   a move, no command can pin or move it there, so the request fails with the reason. A reserved place or a
   pending adoption does not count as joined.
   `canRetirePrevious` speaks only of `replacingNodeId` and is checked against the live record at every read:
   the record is healthy, the Hub answers on another computer, the old computer's main bot
   (`<computer>/goat`) is in it, and the votes without that computer are a majority. Chat channels that still
   connect through the old computer keep it false.
9. The routes are mounted on the local UI router only. Signing out, unbinding or deleting the account
   withdraws the request, because it belongs to the fleet the computer leaves.
10. After 30 minutes no new move starts and the request fails. A move the Hub already accepted is still
    followed to its end in the control record.
11. A refused move is asked for again after 4 s, doubling to 5 min. After a move that the Hub called off, the
    first rest is 64 s, so a target that cannot take the copy does not keep the bots waiting.

## Review

Round 1 (independent, on `ba764faeda`): 0 P0, 1 P1. The P1 was that a new computer with newer activity than
the old one completed without a move and cleared the old one for removal. Decisions 7, 8 and 11 and the
generation check under the lock come from that round.

Round 2 (on `efc06867fd`): PASS, 0 P0 and 0 P1. After it, `da1315497e` added the guard for a computer that has
already sealed its bots, a test of the rank rule and clearer messages. That commit had no separate review.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/7089-b-auto-hub-device-replacement` | This entry | see the pull request |

## Verification Proofs

Linux x86_64, 2 build jobs, 4 test threads. Bot, fleet and Clippy runs are on `da1315497e`. The mesh and ws
runs are on `64597b85aa`, which has the same mesh and ws sources.

| Command | Result |
|---|---|
| `cargo test -p goat2-host-mesh --lib` | 468 passed, 0 failed, 5 ignored |
| `cargo test -p goat2-host-bot --lib` | 543 passed, 0 failed |
| `cargo test -p goat2-host-ws --lib` | 675 passed, 0 failed, 1 ignored |
| `cargo test -p goat2-host --test fleet_auto_hub` | 8 passed, 0 failed (280 s) |
| `cargo clippy -p goat2-host-mesh -p goat2-host-bot -p goat2-host-ws --all-targets -- -D warnings` | clean |
| `cargo clippy -p goat2-host --test fleet_auto_hub -- -D warnings` | clean |
| `cargo fmt --all --check` | clean |
| `python3 scripts/check-layers.py --manifests` | 76 crates, 0 violations |
| `node scripts/check-discipline.ts` | 0 findings |
| `git diff --stat origin/goat2...HEAD -- crates/goat2-host-core` | empty |

`node scripts/check-ratchets.ts` fails on one entry, `host-core-src-lines` 88367 / 88000. This branch changes no line
of that crate, so the baseline is already over.

`fleet_auto_hub/replace_device.rs` runs two desktops over the production RPC with standby copies off. The new
one has newer activity. It joins, refuses to take the Hub while another computer is expected to hold it,
then receives the copy, waits while the old one is cut off, and gets the pinned Hub. The old founder
returns and the Hub stays. The same test failed (the new laptop kept its own Hub and never joined) on a
build in which decision 7 was switched off by mistake.

NOT RUN: `cargo test --workspace`, workspace Clippy, macOS and Windows, repeated runs under load for flakes, Go and
web tests (no Go or TypeScript changed), a run between two real computers.

## Open Gaps

- A second replacement (A by C, later C by D), or a Hub that was once switched by hand. The Hub names bots by the
  computer they were first made on, so C's own key is not in it. The move works, but `canRetirePrevious` stays false
  and the status asks the person to check. Next step: accept a completed move whose source was the replaced
  computer as proof.
- The request yields only while it is active. If the old computer is offline for more than 30 minutes before
  the first shared Hub is chosen, or the person arms after that choice, the new computer can end up with the
  Hub and without the old bots. The status then says so. Arm before signing in.
- A new computer that already has bots of its own keeps them archived when it yields. Nothing warns about it yet.
- A saved warning is final. The person starts the replacement again to check once more.
- The majority check counts votes, not which voters are online.
- Routines with a gate script, a webhook or an event trigger stay on the computer that holds them, by
  design. The new computer cannot see them, so `canRetirePrevious` does not cover them. The window should
  say so when it offers to remove the old computer.
- With `preferMakeHub: false` the channel check does not run, because only the Hub's computer knows the routes.
- The window has no button for this yet. That is a separate slice of #7089.
- A move whose copy takes longer than the 30 minutes finishes, but its status then reads `active: false` until
  the phase becomes `completed`.
