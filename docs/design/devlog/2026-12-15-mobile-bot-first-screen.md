# First Bot list and first conversation on mobile

## What counts

Start at the workspace entry. Count only the actual main and member buttons and the selected chat's messages. A splash, header, layout skeleton or default GOAT avatar does not count. A real empty conversation must still open the correct member. A cached name must never authorize a write. Keep the same signed-in account, route and pairing checks.

Baseline `f228f8aa9b7` includes the Fleet Hub changes. In GOAT 1 `bd37d35b333b`, `apps/mobile/src/Stack.tsx` lines 135 and 783 imported the Bot route eagerly. This implementation keeps the module deferred. It uses the existing navigation, chat, native view and persistence interfaces. No new v1 or external source lift.

## Launch and selection

- `8f03d56f2a5` and `e8624080d3d` start the visible Bots body on its first commit. A Home-only Android launch selects Bots. An explicit destination, a hidden tab and a split layout still use the appropriate workspace path. Hidden Android prewarming stays module-only for Bots. The Threads body and bot creation form load on demand.
- Navigation previously placed two animation callbacks and a transition before each of the list and the Bot detail. Both now request their real bodies without waiting on these callbacks. Other detail pages retain their previous gate. An idle callback warms the Bot route first on the Bots tab. Native rendering resolves on demand with its parent. Unsupported cases still use the React Native list.
- Bot preparation retains the selected thread lease and skips the unrelated SQLite tail query of up to 50 snapshots. The same test confirms that a subsequent Thread tap still warms its page once.
- During a pending main status read, ordinary settled messages from the live roster's current mapped chat can render with the same display key. Only the confirmed session can authorize sends. The preview never enters the outbox acknowledgment path. Task, member, alternate tab, stale owner and attachment handling remain separate.
- `655c7c40c9a` and `7cc88e39708` share owner-qualified reads, skip Slack settings on the launch tab, isolate main face updates and read the quiet shell for a working row. The last excerpt updates as the run settles. `2a1fba31056` distinguishes a waiting Home from eight online machines elsewhere in the fleet.
- Stored non-pooled summaries can show verified names before pending asks only with a single proven scope. With multiple scopes the store resolves the newest matching pair first. Verification repeats on remount. There is no additional cache for a pooled roster.

## Reproduction and validation

- The unchanged five-file baseline passed 64 tests. New tests on the original implementation failed on the two-frame barriers, Android cold links, wrong idle priority, an extra tail query, and a held Hub response. A mounted release-compiler test at `apps/mobile/src/features/goat-bot/GoatBotRouteScreen.pool.test.tsx` supplies status and then the roster to a real registry. Previously no open buttons existed before a frame callback. Now the main and both member buttons have distinct targets in the first ready commit. Refusal removes both members. The delayed-Home cases failed separately on the previous UI and passed in a 95-test focused run.
- The plain 220-message preview made 330 metadata reader calls before and 2 after. In a local alternating Node benchmark with identical fixtures, five warm-ups and 19 measured batches of ten, median time per preview fell from 0.481 to 0.057 ms at 220 messages and from 2.345 to 0.278 ms at 1,000. This is the preview computation only.
- An isolated Replay host was seeded with three profiles. On one iOS simulator the baseline JS bundle built before product edits with Hermes v99 stayed on the single GOAT face and Connecting after the host confirmed all three profiles. With the same paired host, the intermediate Release build `655c7c40c9a` showed GOAT, Atlas and Scout. GOAT opened the seeded reply, Atlas opened its own empty conversation. Repeating the installation comparison reproduced that difference. Device automation overhead is included in observations, so these are functional results only.
- A standalone owner read with no shell or a second overlapping shell failed review at `c7e1f330326`. The recovery tests failed before `fcf6b462a38`. All 54 direct roster tests passed at `63bc3017a58` on independent recheck.
- Related reports cover [stored roster](2026-12-15-mobile-bot-roster-first-open.md), [direct Hub](2026-12-15-direct-hub-roster.md), [Pen connection](2026-12-15-mobile-pen-first-hello.md) and [history](2026-12-15-pen-thread-history-latency.md).

NOT RUN: Matched installed OpenBot comparison, physical cellular handover, battery measurement or store release. The screenshot alone cannot identify a unique cause of a physical-device freeze.

## Handover and Account

A direct Hub can publish the authorized set independently of other machines. A contender that never became the active connection previously replaced the roster observer anyway. The active session could stay healthy and yet lose its Bot Home. The [session lifecycle change](2026-12-15-mobile-pool-session.md) publishes the winner and retires its predecessor. At `22f2cf5fa19`, the combined driver, handover, roster, chat and workspace selection passed 142 tests and the runtime suite passed 4,909 tests across 415 files. The surviving connection accepts exactly one input in the regression. A new roster revision on the same computer gets its own bounded retry after a transport failure. Permission refusal never triggers this retry.

The [Account change](2026-12-15-mobile-account-entry.md) drops stale status and web-session completions when the user switches computers or leaves and returns. The paired iOS Settings → Account → Back → Account check returned the signed-out state with the isolated host. Signed-in scenarios use an isolated test service. The native screen did not reproduce a crash.

The initial mobile-wide test run overlapped the new pending-state test and had one failure. That same assertion failed separately before the UI change and passed after it in the focused 95-test run. Later targeted coverage passed 3,957 tests in 203 files, including the compiler and startup graph. Application startup no longer imports the full Threads screen or New Bot editor from the workspace. The proactive socket listener skips a second parse of unrelated data frames. The six-frame test first counted six extra parses, then zero. The normal wire still validates and processes every frame.

## Fleet updates and incomplete answers

The mobile-wide run before the fleet change passed 10,773 tests with the opt-in fleet measurement. At `e769c17430e`, ten selected files passed 205 tests with the [fleet changes](2026-12-15-mobile-fleet-render-churn.md). In the eight-online fixture, twenty changes to thread headings alone caused forty renders before and zero after. This measures component updates, not a device freeze duration.

With an owner mapping two bots, a response containing only the main bot incorrectly marked the other member as missing. The mounted regression failed before the fix. Bot Home now recognizes an incomplete answer, allows one automatic retry per revision and offers manual retry. Opening a member directly can also retry the exact read without visiting main. The second regression failed without that action. Both pass in the eight-file run of 113 tests with one optional fleet measurement skipped. Mobile type checking and changed-file lint passed.

## Integration with profile updates and cold boot

At `596050bb665` the mobile suite passed 10,785 tests and the shared runtime passed 4,911. After merging `7b374dbc37a`, the main avatar keeps its isolated live subscription and uses the profile image renderer. The owner's last confirmed response stays mounted during the same secondary's refresh, subject to the normal read gate. [Cold boot](2026-12-15-mobile-cold-launch-boot.md) removes the duplicate initial network read and lets presence registration finish independently.

At `8a0c5d4fe9c`, the photo refresh regression caught a second request on owner switch. All of the previous owner's rows had been filtered out. An incomplete read can now schedule its automatic retry only when the main profile matches. A transport failure still gets its own bounded recovery and an incomplete read can be retried manually. The same selection passed 297 tests after the fix. Three files with 30 tests passed after switching the boot tests to wait on observed startup events.
