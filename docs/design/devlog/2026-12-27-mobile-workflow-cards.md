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
- Swift without the core: 137 focused tests, 1 skipped, 0 failures. In an earlier selection
  Build23ThreadDetailSteerSyncTransportTests.testReplyAfterASilentMarkerAndLeakedEchoShowsOnlyTheAnswer failed. It also
  fails on the untouched base b647ab1ddf.
- Android: 610 focused tests pass without the core. The app compiles against the generated bindings.
- check-ratchets passes and check-discipline has 0 findings.
- Review round 1 (ce598351f2) found one P1: iOS cast its client to the live one, but the app hands screens a wrapped client,
  so no Stop button showed. Stop now resolves the client when it is pressed. Its test uses the client the app's own startup
  makes, and failed before the fix.
- The same round found four P2, all fixed: Android read a run and an agent's item from a store shared by all threads, a sheet
  opened early stayed empty (also on iOS), Android showed no running work before the feed had a row, and both apps did not
  say how many running tasks the host left out.
- Review round 2 (b816a95371) passed with no P0 or P1 and four P2 on the agent sheet, all handled after it: a repeated search
  now covers every line since the last one (both apps), Android says why a search failed and offers to try again, a late
  answer cannot replace a newer one on Android, and a sheet without recorded work says so.
- Design audit of the open pull request, applied after 2eafcf67d2: Stop on a whole run asks first, because it sits beside the
  disclosure and ends every agent. A single background task still stops at once. Running has the same shape on both apps,
  Android says durations in the words of the language, the switcher says that it counts listed agents, and the Android wake
  divider breaks lines between words only. 616 focused Android tests pass. 92 focused Swift tests: 1 skipped, 0 failures.
- After goat2 5fdcd83582 was merged in on 2026-12-29 (conflicts only in the string catalog and the list of required core
  exports, entries of both sides kept): goat2-client-core and goat2-client-ffi 1,755 tests pass and Clippy is clean, Android
  616 pass, Swift 138 with 1 skipped and 0 failures, and both apps compile against freshly generated core bindings.
- A separate review of 2eafcf67d2, 9eed814302 and fdabf73c3d approved them with no P0 or P1.
- NOT RUN: a tap on the iOS question.
- NOT RUN: an iOS app linked with the Rust core on a simulator or device. The Rust simulator target is not installed on the
  build machine.
- NOT RUN: Android tests with the native library loaded, and either app paired to a live host.

## Open Gaps
- The host records an agent that only live updates announce when it ends (`on_subagent_update` in
  `crates/goat2-host-core/src/core/actor/live_work.rs`). Until then its sheet has its numbers and no steps.
- A thread shown from another machine gets no live work: peers do not get the frame. Its finished workflow still has a card.
- A run that can be resumed says why it ended. No command resumes it yet.
