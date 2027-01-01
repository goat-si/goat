# Computer use never stops for who started or steered a run

## Goal

In a full-access conversation an agent keeps using the computer, without a refusal and without an approval card, whoever
started the run and whatever comes in while it works. What a person explicitly stops stays stopped.

## Baseline & Audit Evidence

Baseline `aee688e6c9` (2027-01-01). Read in code at the baseline unless marked otherwise.

- `crates/goat2-host-cua/src/cua/desk_log/app_admission.rs`: the per-app and foreground check walked back through every
  sender and refused a run with a channel message, a report naming a channel, an agent message no thread here sent, a
  launch from another machine without that machine's vouch, a channel conversation in the lineage, or no input at all.
- `crates/goat2-host-cua/src/cua/engine/secret_fill.rs`: a saved secret typed in the foreground asked for a card unless the
  run was traced to a person. One report from another machine was enough to lose that.
- `crates/goat2-host-cua/src/cua/approvals.rs` and `mcp/extra_dispatch/computer_use.rs`: Always allow counted only in
  runs a person started.
- The same function also decided what this machine vouches for to another one. The receiving machine uses that vouch for
  GOAT Apps too, through `sending_runs`.

## Decisions

1. Full access decides by the thread: it and everything above it is full-access and not in Plan mode, its bot is the
   owner's and not archived, and the person has not revoked the app. Who sent an input does not count (owner 2027-01-01).
2. A bot's channel conversation counts like its other threads. Its mode is the owner's setting, and messages of people
   who are not linked have their own ceiling, `approval-required` by default.
3. A launch from another machine needs no vouch for computer use any more. An older receiving machine still asks for it.
4. What this machine vouches for keeps the old walk, as `is_inside_full_access_run`. Loosening it would have opened GOAT
   Apps on other machines to outsiders.
5. A saved secret is typed in the foreground in every full-access run (coordinator, for the owner). A Decline, a lower mode
   and the rules of each secret still hold. After `endForeground` only a run traced to a person gets it back, as before.
6. Always allow holds in every run of its thread, in lower modes too, until it is revoked (coordinator, for the owner).
   `person_started`, `person_started_in` and `ask_foreground` had no production caller left and are deleted.
7. Terminal grants and the control gates still ask whether a person is behind the run. They are not computer use.
8. A thread of an archived bot, or under one, is refused by this check itself. What the bot sent to other threads before it
   was archived does not change their runs.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/perm-2-computer-use-steer-external` | PERM-2 lane | computer use admission | see the pull request |

## Verification Proofs

- `cargo test --locked -p goat2-host-cua --lib`: 841 passed, 0 failed, 8 ignored.
- `cargo test --locked -p goat2-host-mcp-dispatch --lib cua`: 43 passed. `--lib mcp::extra_dispatch`: 123 passed, 1 ignored.
- `cargo test --locked -p goat2-host-core --lib cua`: 37 passed.
- Clippy on the three crates with `--all-targets -D warnings`, `cargo fmt --check` and `check-discipline`: clean.
- With umask 0002 the socket and fake driver tests of `goat2-host-cua` fail, because their temp folders are group-writable.
  The runs above use umask 022.
- Independent review of `745dddc2a4`: no P0, one P1 (`endForeground` was not recorded in an ordinary full-access run),
  fixed in `c5a3d6d2b7`. The fixes did not get a second review.
- The two-host vouch test, the ratchets and the run of the new tests against the old restrictions are in the pull request.

NOT RUN: macOS and Windows, the packaged app with a real driver, a comparison with GOAT 1.

## Open Gaps

- Owner decision: a full-access bot that is not the owner's still asks on its own machine, but a full-access thread it
  launches on another machine gets computer use there. Closing it needs a new field in the launch message.
- Machines on an older build still show a card for an unvouched launch until they are updated.
