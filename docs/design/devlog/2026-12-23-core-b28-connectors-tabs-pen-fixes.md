# Core fixes for iOS Build 28 and Android Beta .27: Connect Apps, tab lists, phone routes, Pen shutdown

## Goal

The native apps can replace their own Connect Apps rules with the core projection without losing a rule or a field, keep
the host's word on whether a browser tab list is complete, check device calls against the routes the host really mounts,
and get one error code when the pairing service shuts down.

## Baseline & Audit Evidence

Baseline `ca14ee31d9258f6f96d235be2ecc35e719cbda02` (`origin/goat2`, 2026-12-23). The four findings were reported by
Audit-B28-2. What was found here:

| Finding | Evidence | Label |
|---|---|---|
| An unknown policy that ends in `_blocked` became the personal plan question | `crates/goat2-client-core/src/domains/connectors/google.rs:134` | observed, test failed first |
| The rules of single bots were read and not returned | `crates/goat2-client-core/src/domains/connectors/project.rs:106` | observed, test failed first |
| The email address of an account was dropped | `crates/goat2-client-core/src/domains/connectors/wire.rs:148` | observed, test failed first |
| The host contract has no email field for an account yet | `crates/goat2-contracts/src/connector.rs:235` | inferred from code |
| iOS and Android read `displayEmail` and `email` on `goat2_ios_apps_hub_connect_apps` (`93b5e17373`) and `goat2_android_apps_hub_connect_apps` (`3cdad0dd74`). iOS prefers `displayEmail`, Android `email` | same branches | inferred from code |
| On those branches one signed-out account marks the whole app as signed out, and it no longer counts as connected | same branches | inferred from code |
| The tab list marker lost `tabsComplete` | `crates/goat2-client-core/src/ingest/parser.rs:298` | observed, test failed first |
| Every device route was refused, although the host mounts 13 for a paired phone | `crates/goat2-client-core/src/contract_verify/http.rs:78`, `crates/goat2-host-ws/src/ws/phone_device_preview.rs:100` | observed, test failed first |
| A held login call reported `ERR_PEN_ACCOUNT_LOGIN` at shutdown | 9 of 1,140 runs of the test under CPU load, 0 of 20 runs of the whole file without load | observed |

Cause of the shutdown race: `block` looks at the stop signal and then polls the request in the same step. A shutdown between the
two is missed. It ends the runtime, which drops the task that drives the connection, so the request ends by itself as a
failed login. A Checking probe ended the same way as "not issued".

The same test file had a second flake (1 of 20 runs of the whole file). The final `stopped` event of a room may arrive before
`stop_account_room` returns, and the test only looked at later events.

## Decisions

- An unknown block reads as `free_gemini_blocked`, the only block clients know. It never offers the paid key statement,
  because that lifts only the block it is about.
- `googleAiTransferUnlistedBot` comes with `googleAiTransferPerBot`. `googleAiTransfer` is the rule of the bot in the query, so a client
  that switches to a bot outside the map had no rule to use. When the bot rules cannot be read, the map is empty and this
  field is stricter than the computer. It does not look at the provider of a bot, so a client that knows the provider also
  applies `googleAiTransferPerProvider` and takes the stricter rule.
- One signed-out account keeps a working app `connected` and sets `needsReauth`. The host keeps such an app connected
  (`crates/goat2-host-connectors/src/lib.rs:328`), and its other accounts work. The core already did this. An
  app that is off, failed or waits for consent keeps that state. The rule is now `signedOutAccountRule` in the shared
  fixture, with cases. iOS and Android have to change to match.
- `tabsComplete` is three-valued in the core. The contract reads a missing field as false, so the core looks at the raw frame.
  TypeScript needs no change: its clients read the contract frame itself, which has the field.
- The route table takes all 13 phone device routes. A test reads the host's router source and fails when a route or method
  is added or removed there. It does not see device routes that another router would mount.
- Once a shutdown has begun, a held call always reports `ERR_PEN_RS_SHUT_DOWN`, even if its request ended with a result in the
  same moment. A result is not kept, because a probe cannot tell its own "no" from the shutdown's.
- The independent review (Opus 5.6, read-only, at `32fb8ace14`) returned PASS with no P0 or P1. Its three P2 findings were fixed
  afterwards: the rule text covered states it was wrong for, the provider rule for a bot outside the map was not mentioned, and
  the route test missed a second method. Two of its P3 findings were fixed too: a call could still store a stream or room
  just after the shutdown began, and a test comment was wrong.
- Round 2 (same reviewer, at `259df3a18a`) returned PASS for the complete diff with no P0 or P1. Its P2 was that the rule text was
  still wrong when every account is signed out, and while the client itself runs a sign-in. The text and its tests were corrected
  afterwards, and so was a P3 in the route test. The reviewer has not read these last changes. They touch tests, the fixture and
  this entry only.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/core-b28-connectors-tabs-pen-fixes` | Shared-Core wave A3a | this entry | see the pull request |

## Verification Proofs

Observed on 2026-12-23 on Linux, on the final code of this branch, rebased on `79d1410dee`. The builds ran with one job, because `goat2-contracts` needs about
7 GB of memory to compile.

| Command | Result |
|---|---|
| New tests on the code before the fixes | 8 failed: 6 in `goat2-client-core`, 2 in `goat2-client-ffi` |
| `cargo test -j 1 -p goat2-client-core -p goat2-client-ffi --no-fail-fast` | exit 0, 1,470 passed, 0 failed, 0 ignored |
| `pen_pairing_ffi` whole file, no load | 10 of 10 runs passed |
| `pen_pairing_ffi` whole file, `RUST_TEST_THREADS=4` and a busy loop on every core | 50 of 50 runs passed |
| `shutdown_ends_a_held_call_and_refuses_every_later_one` under the same load | 0 of 1,517 runs failed, 9 of 1,140 before |
| `room_events_carry_their_room_id_survive_a_failing_sink_and_end_at_stop` under the same load | 0 of 557 runs failed |
| `cargo clippy -j 1 -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings` | exit 0 |
| `cargo fmt --check`, `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD` | exit 0, 0 findings |
| `pnpm check:ratchets` | exit 0 on the first base `ca14ee31d9`. Exit 1 on `79d1410dee`: `host-core-src-lines` is 88,367 of 88,000. This branch changes no file in `crates/goat2-host-core` |

- The signed-out account test passed before the change too. It records the rule the core already had.
- `scripts/disk-preflight.sh` exits 1 on this machine because kache and the OpenSSL headers are missing. Free space was 211 GB.
- The `cxc` command is not installed on this machine, so the loop phases ran by hand and this entry is their record.
- NOT RUN: Swift or Kotlin with the new bindings, a live host, a device, and CI.

## Open Gaps

1. The host does not send an account email yet. Until the contract and the host do, `displayEmail` is always null.
2. Nobody has confirmed the order of bot, provider and computer rules with the host lane. Android asks the bot, then the
   provider, then the computer. iOS asks the bot, then the computer.
3. An app that is switched off and has a signed-out account lights the sign-in dot, and offers `enable` first. This is older
   behavior.
4. The base is over the `host-core-src-lines` limit since `c3657a8df7` and `3972fc0cb3` landed. Owner: the lanes of those changes.
5. iOS and Android still use their own rules until they adopt this projection.
