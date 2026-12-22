# iOS: opening a thread on a slow connection

## Goal

On LTE or weak Wi-Fi a thread opens at once with its real title and the messages saved on the phone. The newest messages
follow. A slow or lost connection is named in plain words and never takes messages off the screen.

Reported by the owner on Build 24: a blank screen titled "Thread", then "RPC 'read_page' timed out" after 15 seconds.

## Baseline & Audit Evidence

Base: 489e0e1c2d (Build 24), which already protects saved pages from streaming fragments (SN-R1). Read in the code there:

- A connected thread never read its saved page. It showed nothing until the machine answered.
- `subscribe_thread` went out before `read_page`, without a compact window or batches. The replay shares the socket with
  the page and is much larger, so it delayed the page.
- The page asked for 100 lines and had 15 seconds.
- Retry probed the socket for a short time, then closed it even when it was still delivering.
- The sixth thread subscription dropped the oldest one on the phone only. The machine kept sending it, and the phone still
  counted it as subscribed, so opening that thread again did not subscribe.
- The row above the composer that names the age of the messages had no time to show in the live app.

## Decisions

- **Order.** Saved page, then `read_page` with 30 lines, then `subscribe_thread` with `compactWindow` and `acceptBatches`,
  then the 70 lines before the first page. After a failed page the thread still subscribes. `foldSettledTurns` stays off.
- **Wait.** 30 seconds, and up to 60 while a frame arrived on the socket in the last 5.
- **Refreshes.** Live refreshes wait until the first page and the replay are done. Then at most one runs for all of them.
- **Open request behind the first page.** When the card waits for an answer and the 30 lines do not hold the question, the
  other 70 lines are read before the page is shown as current.
- **Saved age.** The store has no time column, so a saved page carries `savedAtMs` as its first field. Older rows have no
  age, and the row then says "Showing saved messages". An unchanged page is written again after 5 minutes to keep its age.
- **Short page over a longer saved one.** The lines already held are saved with it, so an offline open does not shrink.
- **Rows without lines** count as not saved.
- **Client protocol.** `GoatCoreClientProtocol` is unchanged. `ThreadOpenClientResolver` finds the live client behind the
  gates, as history paging does. Preview and the test clients keep loading whole threads.
- **Retry** keeps a socket on which anything arrived since its probe began.
- **Evicted subscriptions.** Subscription ids belong to the Rust handle that made them. The session coordinator has its own
  handle, so the ids in its unsubscribe frames name nothing on the machine. The unsubscribe goes through the handle that
  opened the feed. The thread on screen is never the one evicted.
- **State.** `ThreadContentState` says what the screen holds and `ThreadLinkState` how the connection does. Only a deleted
  thread replaces messages with an error.
- **Requests on a saved page** stay visible with their buttons off until a page from the machine confirms them.
- **Log.** One line per open with compression, reply size before compression, time to the saved and first page, and direct
  or relay. It has no title and no message text.

## Verification Proofs

- Six tests for the reported behavior ran on the base first. All six failed (9 assertions).
- The renders found a bug that unit tests had missed: the row above the composer never appeared, because it was drawn
  before the client was known and nothing redrew it. `testAViewDrawnBeforeTheLoadHearsThatTheClientArrived` covers it.
- iPhone simulator, iOS 27: the 41 slow-connection tests pass, and the whole thread screen was drawn in eight states, Light
  and Dark, in English and Korean, by `Build25SlowNetRenderTests`.
- Every source file of the core module type-checks for the iOS simulator against Swift bindings generated from this branch's
  Rust source, with no errors or warnings. This covers the bridge code that a build without the Rust core leaves out.
- On the base, two tests already fail on this Mac: `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` and
  `Build24IntegrationTests.testTheThreadsTabShowsNoMadeUpFace`.

NOT RUN: an app linked to the Rust core, because the iOS Rust targets are not installed on the build machine. Also not run:
a physical phone, a paired live host on LTE or a throttled link, and VoiceOver by hand.

## Open Gaps

- The composer's placeholder and "Worked for" are English in every language, as before.
- The waits and delays are the proposals of the plan. The log line is there to check them against real connections.
