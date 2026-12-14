# Mobile feed paging and burst renders

## Baseline and plan

Base `ad596c798b6ecee3d46904360973b4831402485c` on `origin/goat2`, branch `goat/b38d1271`. Follow #5982 with deterministic work counts. Run the mobile Vite react project (Metro compiler flags, jsdom, mocked platform and session boundaries), plus the pure native batch planner and reference reducer. Counts exclude mount unless specified. No device frame-rate claim.

## Eligibility audit

- Thread entry requires the flag, module and registered view. Empty or unready windows show RN. The adapter releases for setup, pending handoff, status lines, pre-revision-1 paging, bad palette, turn targets or local artifacts, pending delivery trouble, failed history anchoring or sender failure. Rich tool detail releases on expansion. Keep collapsed general work, ordinary messages, thinking, folds, toggles, sent status and diffs native.
- `threadFeedNativeRowMapper.ts` blocks HTML, MCP apps, viewed images, pending folds, guest pending, standalone compaction, handoff, secret request and human handoff, leading subagent or proposed plan, prominent work, question answers, failed errors, attachments, workflow opening, compaction commands, system users, context records, attribution, standing instructions, review comments and intent badges. These carry RN presentation or actions. No reason to relax them.
- Bot stays on RN when disabled, unregistered, opened from attention, released for Find or a row jump, opening unread, empty, unrenderable theme, invalid or duplicate rows, repeated refusal or delivery failure. Task cards on legacy or offline hosts, HTML, live visuals, tables, inline Markdown media and image/video attachments require RN. Open questions and failed sends use the RN dock. History alone currently forces RN even with #5988. Use the existing revision-1 asynchronous anchor, edge, inset and refresh API only when it can preserve the reading position.
- GOAT 1 at `916b5ccc1b2` passed shells directly to Home (`apps/mobile/src/features/home/HomeRouteScreen.tsx:325–370`) and filtered Bot work before its RN list (`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:438,785`). Native paging has no v1 equivalent.

## Red measurements

`pnpm --filter @goat/mobile test HomeList.render-isolation HomeRouteScreen.apk GoatBotNativeFeed.test GoatBotScreen.nativeFeed ThreadFeedNativeAdapter ThreadFeed.streaming-memo threadFeedNativeRowMapper ThreadDetailScreen.render-isolation` failed six tests. The 120-card route rebuilt 30 project option arrays and rendered 30 empty group sections (3,600 unused card projections). The list hook and recycler comparator rendered 30 changed rows. Fifteen Bot updates rendered 1,650 historical RN rows, 15 active rows and 15 editor controls. The header stayed quiet. Native Bot repeated 3,300 completed reply checks. The Thread mapper rebuilt 3,300 message rows. Revision-1 paging still selected RN. Test the final prepend, mixed rows and retry before enabling it.

## Results and decisions

Regression commit `240f4e53b97b3a0a7d64439015e9dda436056ca8`, implementation `16eaa8ecf4677ff73f4690f13eb37bca1ef913df`, layer and test follow-up `26740ad449afd8534a583f8fe3e6372d6eec8262`. The same focused command now passes 70 tests in eight files.

| Count after mount | Before | After |
| --- | ---: | ---: |
| Home route commits, 30 updates to 120 local and remote shells | 30 | 30 |
| Home changed rows / unchanged rows | 30 / 0 | 30 / 0 |
| New filter option arrays reaching Home | 30 | 0 |
| Empty group renders / unused card projections | 30 / 3,600 | 0 / 0 |
| Bot RN historical rows / live rows, 15 tail updates | 1,650 / 15 | 0 / 15 |
| Bot editor / header renders | 15 / 0 | 0 / 0 |
| Bot historical reply checks, 110 pairs and 15 updates with live text | 3,300 | 0 |
| Thread historical user / completed Markdown commits, 110 pairs | 0 / 0 | 0 / 0 |
| Thread feed / composer renders on 15 tool updates | 15 / 0 | 15 / 0 |
| Thread native message rows rebuilt on 15 tool completions with text | 3,300 | 0 |
| Revision-1 supported Bot history fixture sent to RN | 1 / 1 | 0 / 1 |

- Home route and list are separate probes. The route substitutes the HomeScreen boundary, while the list uses the production list hook and recycler equality. The populated test now proves both priority and section headers mount and stay quiet. Project renames invalidate the filter options. The empty group projection had no visible output.
- Bot keeps rows whose grouping is unchanged and calls the latest committed selection handler. Reply eligibility uses exact text from the current window, including live overrides. Thread caches immutable presentation and citation work. Workflow, attachment, intent and footer decisions remain live. List traversal, active text parsing and genuine state updates remain.
- The plan audits identified timestamp removal, reply renumbering and context-sensitive workflow eligibility. A same-run prepend failed the first additional regression. The handoff now resolves native answers and file strips to their parent, finds the old item by ID in the new window and uses the following message when its stamp disappears. Changing only the workflow opening still blocks the same cached object.
- Bot uses the existing revision-1 edge signal and asynchronous prepare. The measured load/retry control is accessible at the start, including on short lists. The last prepend retains its inset until acknowledged. Pull refresh follows paging. Older builds keep the existing RN path. No native or wire changes.
- The first layer check and ratchet run found additional Bot-to-Thread imports. The screen now supplies its existing control, and the composer uses the shared callback hook. The layer check passed without allowlist edits. The expanded mobile check includes React Compiler coverage, freeze guard, startup graph, Bot screen, mapper, history and streaming suites. Final gate results accompany the PR head.

At `0c34b9e8720d8b8564ebc0b639a202262443f81a` the extended run reported one compiler failure in 2,495 tests. Passing the ref-reading handler through the render callback triggered a bailout. The shared stable event wrapper keeps ref access in the event. The specific compiler case and the 70 focused tests passed after that change.

NOT RUN: Release Hermes simulator and screenshot. The coordinator owns that check on the pushed head, including short chats, mixed history and the changed populated screen. The counters measure React and projection work, not device FPS or pixel alignment.

## Follow-up verification

The full mobile run at `9427fadfdae9aef321fe7b1d497e855fc3ff241b` passed 10,276 tests with the existing opt-in Fleet benchmark skipped. Two stronger probes then failed at that head. Recreating history objects on every Bot update rendered 1,665 rows instead of 15. A native load followed by returning to the bottom and receiving a table left RN end-follow disabled. The screen now compares all fields of projected messages within the same chat and clears the above-end flag when native pins. The tests also change delivery, grouping and question choices to prove those updates still reach the list.

Astra High (default tier) and Grok 4.7 independently reviewed the implementation at `16eaa8ecf4`. Astra found no blocker. Grok's P1 was the end-follow failure reproduced above and fixed in `f8b77a4ebf5f586c693294bf82416f4972ac5341`. Its remaining P2 reproduced on that commit when layout returned no visible anchor. Like Thread, Bot now leaves the view mounted and permits retry. A rejected native call still releases to RN.
