# Running workflows on iOS and Android

## Goal
A phone shows a running workflow in its thread: where it is, the agents that matter most, what failed, and a way to stop
it. A person opens one agent to read its work and goes on to the agents beside it. Both apps draw the same.

## Baseline & Audit Evidence
Baseline `b647ab1ddfa6c9874a49f7ed94cda13d7e3e19c9`, 2026-12-27. Read from code:

- No client drew `thread_live_work`. The records were there (`crates/goat2-client-ffi/src/workflows_ffi.rs`).
- The records left out the agents after the fifth, each agent's id and each agent's error, so a card could not list the
  rest and a sheet could not open an agent's work.
- `apps/mobile-ios/Sources/Core/RPC/LiveGoatCoreClientFrames+HostFrames.swift` switches over every frame kind of the
  core and had no case for `threadLiveWork`, so iOS could not compile against bindings of this baseline.
- iOS put unknown frames in the bulk queue. The snapshot could then overtake the `thread_caught_up` it belongs to.
- Android dropped the input of a turn that background work started, unless its text looked like a delivery.
- `ALL_HOST_FRAME_WIRE_TYPES` on Android did not name the frame.

## Decisions
- The core stays the only place with rules. It gained `more_agents`, `agent_id` and `error`. The Mac and JVM stand-ins
  project nothing.
- Each app calls `subscribed` at `thread_caught_up`: the host sends its work after that frame, and nothing when nothing
  runs. A lost connection clears the threads that came over it.
- A card stands where the workflow's item is in the feed, and the live state replaces the recorded one. Work that no row
  shows, such as a run that outlived its folded turn, follows the newest row.
- A card follows `auto_open` until a person opens or closes it.
- An agent of a workflow that has a card draws no second row.
- Stop sends the target the core made for the live row. One agent inside a workflow has no target of its own, so Stop is on
  the run and on each separate task.
- Every state has a shape and a word. Stopped is neutral. After a run ended, an agent last heard of as working reads as
  stopped.
- Token counts are in the agent's sheet only.
- The input of a turn that background work started draws as a divider that names the work. Its text is for the model.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/mobile-live-workflow-subagent-ui` | mobile workflow lane | client core records, iOS, Android | see the pull request |

## Verification Proofs
Run on 2026-12-27 with base 2d0452f744f merged in.

- iOS sources compile for the iOS simulator against the generated bindings, with no error and no warning. This found four
  build errors that builds without the core cannot show: three files lacked the core import, and the wake helper did not
  take a missing entry.
- 19 focused Swift tests pass on macOS with the Rust core linked. One reads the host's contract fixtures through the core.
  Without the core that test is skipped.
- Swift without the core: 41 focused tests, 1 skipped, 1 failure. The failure,
  Build23ThreadDetailSteerSyncTransportTests.testReplyAfterASilentMarkerAndLeakedEchoShowsOnlyTheAnswer, is also on the
  untouched base b647ab1ddf.
- Android: 75 focused tests pass without the core. The app compiles against the generated bindings.
- check-ratchets passes and check-discipline has 0 findings.
- NOT RUN: an iOS app linked with the Rust core on a simulator or device. The Rust simulator target is not installed on the
  build machine.
- NOT RUN: Android tests with the native library loaded, and either app paired to a live host.

## Open Gaps
- A thread shown from another machine gets no live work: peers do not get the frame. Its finished workflow still has a card.
- A run that can be resumed says why it ended. No command resumes it yet.
