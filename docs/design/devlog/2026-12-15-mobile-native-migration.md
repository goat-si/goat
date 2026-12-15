# Mobile native migration verification

GOAT 2 now opens the Bot Home grid and member rows through UIKit and Android views on linked builds. React Native coordinates navigation, the composer, permission checks in the UI and rendering of unsupported content. The host enforces authorization. The Rust cache contains sealed display summaries. Those summaries cannot grant a history read or a send. Pool membership requires a current owner and live profiles.

The default for a linked machine WebSocket is Rust when durable recovery is available. Two consecutive unconfirmed foreground activations trigger Go recovery on the next launch. An existing rollback stays in effect. Pairing, HTTP, discovery and shared route persistence still use Go. The temporary transport control and its nine sets of translation entries are gone.

## Landing record

The starting point was #6074 at `b64506f7a36`. The table records the commits on `goat2`.

| PR | Change | Squash |
| --- | --- | --- |
| #6082 | Prepare the relay list off the UI thread | `71cc3f75006` |
| #6083 | Wait for the applied roster and its owner | `09aa59ea84a` |
| #6084 | Store verified summaries through the Rust cache | `1a2c5cf6f59` |
| #6085 | Render the pinned grid and member list natively | `6c080778d88` |
| #6086 | Recover a missing roster after an empty resume | `593287649ee` |
| #6089 | Share overlapping preference reads | `d7e49226d35` |
| #6091 | Keep authenticated route hints across transport changes | `7e055265714` |
| #6093 | Prepare the selected conversation and handle native unread rows | `ba2033b7e49` |
| #6095 | Default to Rust and initialize Android hints on first use | `3d218a36ddb` |
| #6094 | Retire old media requests and bind files to both identities | `cb21ba72001` |

## What ran

The tree at `cb21ba72001` matches the tested integration tree `c2f3df76d6b4` byte for byte. It passed 400 focused checks and then 11,006 mobile tests in 1,141 files with `GOAT2_FLEET_PERF=1 pnpm --filter @goat/mobile test --maxWorkers=4`. Workspace type checking, changed-file lint, repository discipline, ratchets and surface parity passed. The Go bridge passed its race suite. The transport and cache reports include 40 Rust transport checks without default features and 25 binding, transport and cache checks on the shared-store head. Android module test reports showed 14 roster, 28 feed and 35 Pen checks. The Swift feed harness passed 306 checks.

Each mobile PR has a paired iOS Release Hermes screenshot on its final head. The integration run used the Dev variant with required Rust linkage and a seeded Replay host. Opening the main bot showed the seeded history. Background and foreground kept one composer and one copy of each message section. On the chat PR, a draft entered in Atlas was absent in Scout and recoverable in Atlas. The test cleared it without sending. Settings and Account opened without a real sign-in. About showed no transport switch.

Three separate launches of the combined simulator build after the mobile test run each logged a Rust open followed by three live profiles in the same process. The simulator kept the existing test pairing.

| Launch | Process start to populated list | Rust open event to populated list | Native props to populated frame |
| --- | ---: | ---: | ---: |
| 1 | 3,051 ms | 95 ms | 15.3 ms |
| 2 | 3,114 ms | 104 ms | 13.3 ms |
| 3 | 3,081 ms | 107 ms | 15.7 ms |

These intervals overlap. Median time from process start was 3,081 ms. The median interval from the Rust open event to display was 104 ms. It excludes the time to establish the connection. Another launch during local testing took 6,102 ms end to end. There was no matched before-and-after run. The timings identify where to measure next and do not establish a speedup.

## Limits and recovery

The pre-upgrade media cache did not identify which account or self pairing produced a file. Both paths now need a fresh authorized download for those files. A write already past its final ownership check may complete. A stalled native retirement can hold the identity queue until restart. In the roaming test a lost acknowledgement followed by two handovers produced a single submission.

NOT RUN: physical cellular handoff, battery use, comparative OpenBot latency, Android emulator interaction after control paused, or real account operations. The reported freeze on a physical phone has no confirmed single cause. No builds were distributed.
