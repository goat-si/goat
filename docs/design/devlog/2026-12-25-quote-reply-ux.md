# Quote reply UX: structured quotes on web, desktop, iOS and Android

## Goal
Quoting a message in a bot chat or a thread shows a small quote card above the composer, and later above the sent
message. The person's own words stay the main content. The model receives the whole quoted message. Messages already saved
with a leading `>` block show the same card.

## Baseline & Audit Evidence
Baseline `e1b432fe3fa3d29bd12d5537f79b0c5bbefb8d73` (goat2, 2026-12-25). Read from code unless labelled otherwise.

- Reported (owner screenshot, iOS bot chat): a quote of a bot answer fills 18+ lines of the sent bubble with `>`, `**`,
  a raw link and table pipes, is cut inside the table, and pushes the question to the last two lines.
- iOS `GoatBotMessageActions.swift` `formatQuotedReply` cuts at 400 characters and `mergeQuotedReplyIntoDraft` puts the
  block in the draft. Threads reuse it (`ThreadDetailViewModel+ConversationActions.swift:73`).
- Android has the same rule twice (`GoatBotMessageActions.kt:141`, `ThreadMessageActionSheet.kt:209`).
- Web threads insert `>` text (`composerHandleContext.ts` `formatQuotedReplyInsert`). Web bot chat already keeps a reply
  target and chip (`BotChatPolish.tsx`), then adds the `>` block when it sends (`botChatText.ts` `withReplyQuote`).
- `send_input` is a closed frame. A host that does not know a field refuses the frame, so a client needs a capability.
- `input.accepted` must fit a 64 KiB log line (`core/actor/accept.rs`), so the whole original is never stored again.
- Turn starts and steers both build engine text in `apply_turn_skills_and_sender` (`core/actor/started.rs`).
- Editing a queued input clears `contextRecords` (`fold/event.rs`), so a quote stored as a context record would be lost.
  An unknown record kind also fails to parse on an older reader. An unknown optional field is ignored in a log line.

## Decisions
Revision 3, after audit rounds 1 and 2. "F1" to "F22" are round 1 findings, "R2" marks round 2.

1. **Contract.** New `QuotedMessage` in `goat2-contracts`, optional `quotedMessage` on `send_input`, `input.accepted` and
   `QueuedInput`, omitted when absent.
   `{ excerpt, messageId?, selectedText?, authorLabel?, authorKind?: person|bot|agent, authorBotId?, sourceThreadId?, sourceMachineId? }`.
   Limits in Unicode scalar values, the ellipsis included: excerpt 1 to 600, `selectedText` 8,000 (the web selection limit),
   label 200, ids 256. No control characters except newline and tab in the two texts. `messageId` is absent when the
   original can no longer be named. `sourceThreadId`, `sourceMachineId`, `authorKind` and `authorBotId` serve the bot-to-bot lane.
   `sourceMachineId` keeps equal thread ids on two machines apart (coordinator request). A quote that names another machine
   always uses the excerpt here.
2. **Message ids (F8).** `messageId` is the host's own id: `inputId`, assistant `messageId` or item `id`, or `notify:<seq>`
   for a `user.notified` line. Each client row stores it as a field of its own, set where the log line is read, and never
   parses it out of a row id. The host also matches an input's `clientRequestId`, for a row that was just sent.
3. **Capability and fallback (F1).** `quoted_reply/1` in the phone and mesh hellos and `host_status.quotedReply`. While it is
   unknown the message waits. For a host or peer without it the sender puts the excerpt back as the old `>` block. The form
   chosen for the first attempt is saved with the outbox entry and every retry uses it. The host also treats a retry as the
   same send when the logged input has no quote and `fallback_text(quote, text)` equals the logged text. That covers a
   home host whose peer was upgraded between attempts. `fallback_text` is one function for sender and dedupe. It uses
   `selectedText` when present and returns the bare text for a slash command (R2). If a host refuses the structured form with
   `bad_frame`, nothing was written, so the entry changes to the fallback form once (R2).
4. **Full text for the model.** At delivery the host looks up `messageId` off the async workers, reading pages backwards in the
   thread and then along `forkedFrom` with the epoch and sequence checks of `inherited_page` (F2). It applies the latest
   `input.changed` text (F7) and reads a cut item from its blob. It appends a `<quoted_message>` block after the person's text.
   - One quote gives at most 24,000 characters, start and end kept with a marker between. A turn gives at most 48,000 in
     total, and quotes past that use the excerpt (F11).
   - The lookup starts at the ancestor when `sourceThreadId` names one, and otherwise at the thread itself. It stops after 20,000
     lines in total, then uses the excerpt (F11, R2: 4,000 was too few for threads with many tool calls).
   - `selectedText` is included whole, marked as the part the person chose, before the original (F6). It counts towards the
     48,000 characters of the turn. One that no longer fits is replaced by its excerpt.
   - Old ACP logs use one item id in several runs. The original is used only when the stored words tell which message was
     quoted. Otherwise the model gets the excerpt. A notification must also hold the quoted words.
   - Attributes are escaped. An opening or closing tag of the block inside the content is neutralised whatever its case or
     spacing. The block says that it is quoted reference material and which form of the text it holds (F12).
   - The logged text never changes.
5. **Slash commands (F5).** A command is `/`, a letter, then letters, digits, `_`, `-` or `:` up to a space or the end, so a
   path such as `/tmp/a.log` is ordinary text (R2). A command gets no block and no fallback quote, and the quote does not count
   as structured input for command recognition. Clients use the same test and send a command without the quote, so no
   sent message shows a quote that the model did not get.
6. **Not in this change.** The full text of a thread that is not an ancestor needs an access check of its own and belongs to the
   bot-to-bot lane, so such a quote uses the excerpt. An agent run that sends `quotedMessage` is refused until then.
7. **Every place that copies an input (F3).**

   | Place | Rule |
   |---|---|
   | fold: queue, steer, resend hold, checkpoint | keep, also when the queued text is edited |
   | failed-run retry (`preparation.rs`), usage-limit resume (`usage_limit.rs`) | copy |
   | dedupe rebuild from the log | compare, with the rule of decision 3 |
   | handoff, branch carryover, portable fork, side chat parent, remote thread context, bot session brief (`brief.rs`), pre-compaction summary and its queued inputs (`pre_compaction.rs`) (R2) | write the excerpt before the person's text |
   | connector purge (F4) | in covered lines replace excerpt, selected text and label for every author, drop `messageId`; a quote whose `sourceThreadId` is an affected thread is purged too (R2) |
   | Hub archive (F9, R2) | write the quote into the text with `fallback_text` and clear the field, because an older receiver refuses a manifest with an unknown field; over the line limit, drop the quote |
   | web queue fold (`queueFold.ts`) and its Rust pair (R2) | copy |
   | `truncate_log_line_text` in thread reads (F19) | clamp excerpt and selected text too |
   | message rerouted to another bot (F10) | the host sets `sourceThreadId` to the chat it came from |
   | slim logs for approval readers | drop |
   | quick-message check for bots (F13) | a quote counts like an attachment in both callers |
   | dispatch to a peer | send, or fall back as in decision 3 |
   | iOS "work locally", mobile outbox replay | copy |
8. **Edit and rewind (F14).** The host copies the quote of the message being edited, and the 64 KiB check includes it before the
   session is retired. One run can carry several inputs, so `rewind_branch` gets an optional `editedInputId`, sent only with the
   capability. The host checks that the input belongs to the run. Without it, the quote is copied only when the run has exactly
   one input a person wrote (R2). Removing a quote while editing is not offered. A legacy `>` message is edited as its
   body, and the client puts the same quote text back.
9. **Shared logic.** `goat2-client-core/src/quoted_reply` with a TypeScript pair `packages/goat2-client/src/quotedReply.ts`, held
   together by `tests/fixtures/quoted-reply.json` and an entry in `client-parity-pairs.json`. FFI for both apps.
   `legacy_quote_text` lives in `goat2-contracts`, because the host needs it too.
   - `quote_excerpt(markdown)` removes quote, heading, list and emphasis marks, keeps link labels and drops image targets.
     A table becomes its header cells joined with ` · `. A code block becomes its first non-empty line. It adds no words, so
     it needs no translation. Quoting a message that itself has a quote uses that message's body (F15).
   - A cut falls at a space when one is near. It never falls before a combining mark, variation selector, skin tone or
     joiner, after a joiner, inside a flag pair, or inside decomposed Korean. This is a written rule with vectors, because
     platform text segmenters differ (F15).
   - `split_legacy_quote(text, has_attachments)` takes a leading run of `>` lines, a blank line, then a body. The body may be
     empty only when the message has attachments. Anything else is left alone.
10. **UI (F16).** One quote component per platform with plain values and callbacks and no store access.
    It is a flat block, not a card in a card (`PHIL-01`). It has no fill, border or stripe of its own. A small quote mark, the
    author label and up to three lines of excerpt in muted ink sit above the text, separated by space.
    - In the composer it sits inside the composer surface where attachments sit, with a 44 pt or 48 dp close target and Escape
      on web when no menu is open. Escape gets a tier above "stop turn" in `escapeStack.ts`, so one press never does both (F20).
    - Tapping it in a sent message scrolls to the original and highlights it briefly, without motion under Reduce Motion. If
      the original is not loaded or is gone, the stored text opens in a sheet or popover.
11. **Text consumers.** Copy, edit, find, titles and export use the person's own words. Queue rows show the quote block. Find
    searches a legacy message's body, and opens the stored quote when the match is inside it (F21).
12. **Drafts.** The quote is saved with the draft, restored after a restart, and cleared by send or by the close button. If a send
    fails, the message keeps its quote for retry.

## Audit Rounds
| Round | Reviewer | Verdict | Result |
|---|---|---|---|
| 1 | Opus 5.6, high, independent | FAIL, 6 P1 | F1 to F16 are in revision 2. The report arrived cut off inside F16. |
| 2 | same reviewer, continued | FAIL, F3 open and 2 new P1 | All in revision 3, with every P2. The reviewer states that coding can start once F3 and the two new P1 are in the plan with the named tests. |
| Code 1 | Opus 5.6, host, shared rules, web | FAIL, 1 P1 | fixed in the fa039435db commit |
| Code 1 | Opus 5.6, iOS and Android | FAIL, 2 P1 | fixed in the fa039435db commit |
| Code 2 | same reviewers | PASS twice, small findings | fixed in 28a1f0e5e7 |
| Code 3 | Opus 5.6, both merges with goat2 and all later commits, at c4302511430e | PASS, 2 P2 and 2 P3 | fixed in 72f1822bad. That commit and the two merges after it had no independent review |

## Work order
| Step | Scope | Failing test first |
|---|---|---|
| B1 | contracts, fold, purge, archive, slim logs, dedupe, generated types | round trip, limits, old line without the field, queued edit keeps the quote, purge with rebuilt checkpoint, retry in the fallback form (also for a command and a selection), retry with another quote conflicts, archive read by the old struct shape |
| B2 | host lookup, prompt block, transcripts, retries, capability, peer fallback, rewind | whole table after the excerpt cut, selection in the middle of a long answer, fork ancestor, edited original, missing id, other thread, steer, `/goal`, turn limit, tag in the content, handoff, carryover, bot brief, pre-compaction, both retries, near-limit rewind, editing the second message of a run |
| B3 | shared rules in Rust and TypeScript, FFI, core draft | the owner's example rewritten without personal content, golden vectors with Korean, joined emoji and flags |
| B4 | web and desktop, threads and bot chat | composer block, sent block, legacy block, selection, outbox form kept across a capability change |
| B5 | iOS, threads and bot chat | send payload, draft restore, legacy split, host id on every row kind |
| B6 | Android, threads and bot chat | same cases as iOS |
| C | full checks, independent review, screenshots, PR | |

## Active Branches/SHAs
| Commit | Scope |
|---|---|
| `4d01e1bfd1` | B1 and B2: contract, host lookup and prompt block, purge, archive, dedupe, rewind |
| `8c055a5f83` | B3: shared rules in Rust and TypeScript, FFI, web outbox |
| `6ae6060958` | B4: web and desktop, threads and bot chat |
| `f3518dd2a2` | B4: browser test, demo scenes, tone and position of the block |
| 2e441b48e3, 393c17bce8 | B5 iOS and B6 Android |
| fa039435db, 28a1f0e5e7, a9a819e9fc | review fixes |
| 97e64f741d, a8bef1ee0e, 0e16d39922, 222589f241 | merges with goat2 |
| 413e9462bc | two quote rules moved from goat2-host-core to goat2-contracts, so its line limit holds |
| 72f1822bad | both quotes stay when two drafts join, and Live Voice gets the quoted words |

## Merge with goat2
- goat2 had added Quote reply for selected words on iOS and Android, which pasted > text into the draft. The words now go into
  the quote as selectedText, with the ID of their message. Four tests asserted the pasted text and now check the quote.
- goat2 keeps the unsent words of a bot chat on Android apart from the same chat opened as a thread. The quote is now part of
  that same draft.
- goat2 moves a web draft to the restarted host. It now takes the quote along. When two drafts with different quotes join, the
  earlier quote stays and the later one is written above its own words.

## Verification Proofs
| Check | Head | Result |
|---|---|---|
| Clippy, workspace, `-D warnings` | `4d01e1bfd1` | pass |
| `goat2-host-core`, `-bot`, `-mcp-dispatch`, `-ws` tests | `4d01e1bfd1` | 2,857 pass |
| shared quote vectors, Rust and TypeScript | `6ae6060958` | pass |
| `@goat2/client` tests | `6ae6060958` | 4,268 pass |
| web typecheck, ratchets, parity, i18n, regex, layers, lint | `6ae6060958` | pass |
| `check-web-flat`, entry bundle | `f3518dd2a2` | pass |
| `e2e/quote-reply.spec.ts`, bot chat and thread, Light and Dark | `f3518dd2a2` | 4 pass |
| full web unit and perf run | before `6ae6060958` | 15 failed. 2 came from this change and are fixed. 1 passed when run alone. 12 (`AccountMeshJoinPanel.recovery`, `notifications.perf`) fail the same way on the baseline |

| workspace Clippy with warnings as errors | 222589f241 | pass |
| Rust tests of ten crates | 222589f241 | 6,873 pass, 1 failed under load and passed 3 of 3 alone (a_lost_start_answer_is_asked_again_and_never_placed_twice) |
| web unit tests | 222589f241 | all pass except 11 in AccountMeshJoinPanel.recovery, which fail without this change too |
| @goat2/client tests | 222589f241 | 4,337 pass |
| typecheck, ratchets, parity, i18n | 222589f241 | pass, no limit raised |
| e2e/quote-reply.spec.ts | 222589f241 | 4 pass |
| iOS test classes around quotes, drafts, menus, queues and scrolling | 222589f241 | 293 pass |
| Android unit suite, JDK 17 | e0f67608ff | 5,910 run, 0 failed, 30 skipped |
| iOS app paired with a scratch host, bot chat and thread | 222589f241 | quote, send, jump and highlight work. The log holds clean text with the quote beside it (read at 72f1822bad) |

NOT RUN: a live check on an Android device or emulator (the shared one was paused by a person), so the Android pictures are
rendered without a device. Also not run: the full iOS suite after the merges, TalkBack, spoken VoiceOver, a real model turn,
Release builds, and CI jobs behind labels.

## Found while building
- **iOS tests on a Mac (2026-12-26).** Eight quoted-reply tests failed in `swift test` at 8bb2f7c8a7. Two of them had found a
  product bug. `projectThreadPageLocal` did not call `markingQuotes`, so a thread page lost its quotes and showed the block for
  the model. The iOS app uses that projector when the Rust projection fails. It now marks quotes as the Rust path does.
  The other six check the excerpt, the split of old messages and the length limit, which only the Rust core has. On a Mac without
  the core they run their other assertions and then skip (`requireSharedCore`). An iOS build never skips them.
  Results on macOS: `swift test --filter QuotedReply` ran 44 tests with 6 skipped and 0 failures. The code review
  (gpt-6.1-terra) found nothing.
  The full `swift test` with the same skips went from 10 failed tests at 8bb2f7c8a7 to 2. Both also fail there
  (`LiveBlindSpotBuild6QAFixesTests` testBug2, `SavedThreadsTests` testThreadsThatTheFirstAnswerLeftOut).
  NOT RUN on the Mac used: seven tests that send a mouse click to a window. Two of them hang in that click there, one also in runs from before this change.
  NOT RUN: the local projector on iOS with the core linked, because nothing forces the Rust projection to fail there.
- The bot chat's own reply chip is gone. Threads and bot chat use the same block and the same draft.
- Tailwind scans only the files in `apps/web/v1-lift-manifest.json`, so the block's muted colour did not apply until
  `QuoteBlock.tsx` was listed there. `check-web-flat` guards this.
- Web offers Reply on answers and on selected text, as before. The mobile apps also offer it on a person's own message, and
  the web shows and follows such a quote.

## Open Gaps
- A person's own words after a typed blank line and `<quoted_message ` are cut when the engine's copy of that message is shown
  (`GoatQuoteLog.Facts.words`). The iOS page, feed and bot chat share this rule. Found in review on 2026-12-26, not fixed.
- `BotChat.tsx` has 999 lines and the limit is 1,000, so B4 moves code out of it first (F17).
- An oversized `user.notified` text is cut without a blob, so its full original cannot be recovered (F18).
- Older clients show no quote for a structured message, and a downgraded host delivers a queued one without it (F22).
