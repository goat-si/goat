# Bot cross-thread UX on web and desktop

## Goal
A person can tell at a glance when a bot wrote into a thread, when a turn wrote to a bot, and which bot a message goes to.

- A message from a bot's thread is a left-aligned card with that bot's face, name, machine and a clean one-line preview.
- A turn that messaged a bot shows that bot's face, name and what was sent, and opens the bot's chat with one click.
- `@` lists bots. In a bot chat a pick docks "Sending to <bot>" above the composer, in any other thread it inserts a bot chip.

The host side (extra wire fields) is a parallel lane. This branch works on the current host and only reads those fields when present.

## Baseline & Audit Evidence
Baseline `3a9bd6149deb45c01166d5996234f1dc690f231a` (2026-12-23). Everything below is inferred from reading code at that commit unless marked observed.

| # | Finding | Where |
|---|---|---|
| B1 | A bot thread turns every cross-thread input into a grey system notice during projection, so no row component ever sees the sender | `apps/web/src/timeline/projectThread.ts:513-534` |
| B2 | In other threads the input row written before the engine echo drops `createdBy` and `senderThreadId`, so another agent's message is drawn as the person's own right-aligned bubble | `apps/web/src/timeline/projectThread.ts:583-596` |
| B3 | The bot chat drops every agent message, peer bots included | `apps/web/src/bot-home/botChatRows.ts:58-68` |
| B4 | The turn card keeps the thread ids of a `thread.send` call and none of its text | `apps/web/src/components/chat/goatThreadCalls.ts:75-115` |
| B5 | `@` leaves out all bot threads | `apps/web/src/composer/composerUnifiedMentions.ts` (threads, step 4) |
| B6 | The host already routes a bot-chat message that carries one `bot` context record to that bot's session thread. It refuses the record outside a bot chat and refuses an archived bot | `crates/goat2-host-channels/src/bot_address.rs:131-200` |
| B7 | A routed message is confirmed but never logged in the chat it was typed in, so its outbox row would stay there | `packages/goat2-client/src/outbox.ts:229-257` |
| B8 | `dock.beforeSend` declines the open approval of the current bot before a message leaves | `apps/web/src/requests/useDock.tsx:130` |
| B9 | A `thread` context record ignores unknown fields on the host (internally tagged serde enum without `deny_unknown_fields`), so an extra `botId` is safe | `crates/goat2-contracts/src/context.rs:20-93` |
| B10 | Sent `[Thread: x](thread:id)` links are drawn by `MarkdownThreadLink`. `UserMessageContextChips` only receives `goat-context://` references | `apps/web/src/components/chat/MarkdownThreadLink.tsx` |

## Decisions
1. **Identity comes from the loaded roster.** `host/botIdentity.ts` keeps one index per `state.bots` object (session thread and chat tabs to profile). Rows subscribe to a single profile reference, so card and streaming frames do not re-render them. A bot on another machine is recognised by its relayed `bot` card. No request is sent.
2. **Projection keeps the sender.** Cross-thread inputs keep `createdBy` and `senderThreadId` in every thread. In a bot thread an `update` notice with a sender becomes a message row. Decision answers, closed questions, watchdog wakes and `<remote_reports>` keep their current handling.
3. **The bot chat keeps only peer bots.** `botChatRows` takes a predicate for "this thread belongs to another bot". Workers, reports and watchdog wakes stay hidden.
4. **The target is part of the draft.** It is stored beside the draft text. If it were component state, a reload or a chat switch would keep the text and lose the target, and the message would go to the wrong bot.
5. **A routed message acts only on its target.** It goes as a follow-up, does not decline the current bot's approval, is not taken as a local `/clear` or `/compact`, and leaves this chat once confirmed. A failed one stays with Retry, and "copy to composer" restores the target.
6. **Bots are offered only where they can be reached.** The roster is this machine's, so a thread on another machine lists none.
7. **Sent bot chips live in `MarkdownThreadLink`** because of B10. A chip gets a face only when its thread id resolves to a bot. The label alone never does.
8. **Faces are still.** `StillBotFace` draws the shared face art with no motion hook, observer or timer.

Polish spec from the coordinating thread (2026-12-23), which replaces the matching parts of the visual spec below:

9. **One row for inbound, outbound and peer messages.** Still 20px face, name, one-line preview, neutral status text,
   chevron. The row toggles its body and Open is its own button. No colored status dots, spinners or side accents.
10. **Position decides what a bot pick means in a bot chat.** At the start of the message it is the recipient. Anywhere
    else, and in every other thread, it is a reference chip. The bar shows only for a bot other than this chat's.
11. **Consecutive updates from one bot are one row with a count** until a person speaks. Opening it shows every message.
12. **No state is inferred from timing.** "Replied to", the loop limit and delivery states need explicit host data.

Review and size follow-ups (2026-12-23):

13. **A group is compared with its folded messages** (`rowStability.ts`), so each later update shows. Groups unfold while
    find is open, because find looks a message up by its own row.
14. **With storage full, an older saved draft is reused only when its recipient matches.** Otherwise the text is kept
    without its large pastes. A draft over 16 KB that has no large paste to leave out is dropped from storage until a write
    fits: losing the draft on a reload in that state is preferred to sending it to the wrong bot.
15. **Two dialogs load when they open.** The rows, bar and chip added about 8.9 KB gzip to the bots first frame, over its
    budget. `ProactiveDraftModal` and `ComposerAddSecretDialog` open only on a click or command, so they left that frame. The
    budgets are unchanged. Opening Add secret takes focus out of the editor, so a key pasted while the dialog loads never
    lands in the message.
16. **An open question never changes a draft's recipient.** It owns the composer's text while it is open, and the draft it
    set aside keeps its own target. A message to another bot cannot be copied into an answer.
17. **Files in a chat that can address bots upload without a thread**, as a new thread's do. The host binds them to the
    thread that takes the message, so a file can go to the bot picked as recipient.
18. **A message with linked context keeps its own row.** Record ids belong to one message.

## Wiring
| Layer | Inbound card | Outbound card | `@` pick in a thread | `@` pick in a bot chat |
|---|---|---|---|---|
| Source | `input.accepted` / echo `senderThreadId` | `thread.send` `args.text`, result ids | `state.bots` | `state.bots` |
| Logic | `projectThread.ts`, `crossThreadPreview`, `botChatRows.ts` | `goatThreadCalls.ts`, `turnThreadTargets.ts` | `composerUnifiedMentions.ts`, `mentionSections.ts` | same, then the draft store `botTarget` |
| View | `CrossThreadRow.tsx` from `TimelineUserMessageRow.tsx` | `TurnThreadCards.tsx` | `composer-bot` node, `MarkdownThreadLink.tsx` | `ComposerBotTargetBar.tsx` in the composer's banner dock |
| Exit | Open goes to the bot's chat, Expand shows the body | Click goes to the bot's chat | `thread` record | `bot` record on `send_input`, ✕ clears it |

## Visual spec
- Inbound card: full content width, left-aligned, `rounded-2xl`, `border-border/60`, `bg-muted/45` (the report card's surface). One line: 20px face, name (semibold), role word, machine when remote, preview (muted, truncated), open and expand buttons. Expanded: body, attachments, then a quiet footer with source, time, copy and open.
- Other threads: the same card frame with the existing thread glyph and no face or role word, so a bot is the only sender with a face.
- Outbound card: the current card frame. 28px face in place of the send glyph, name with role word, "Sent: …" line, status dot on the right.
- Target bar: `ComposerBanner` attached surface, one line, 16px face, "Sending to <name>", ✕.
- Text sizes and colors come from existing tokens. No new color, shadow or animation.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-cross-thread-ux-web` | web lane | `apps/web`, `packages/goat2-client` | code at `6145e0218d` (2026-12-23), base `b1ce71ef16` merged in |

## Audits
| Round | On | Result |
|---|---|---|
| Plan audit | `3a9bd6149d` | 1 P0, 7 P1. The recipient now survives empty text, reload and stash, and the logged sender decides who wrote a message |
| Code review 1 | `796d5aea44` | 2 P1, 6 P2, fixed in `f12d08c74b` |
| Code review 2 | `f12d08c74b` | 1 P1, 1 P2, fixed in `94e6231ce3` |
| Whole-branch review | `fbf5423b27` | 2 P1, 1 P2, 2 P3, fixed in `42025427a7` |
| Fix check | `f40743f0c6` | 0 P0, 0 P1, 2 P3. One is fixed in `6145e0218d`, the other is under Open Gaps |

## Verification Proofs
Observed 2026-12-23 on `6145e0218d`, except where another commit is named:

| Command | Result |
|---|---|
| `pnpm typecheck` in `packages/goat2-client` and `apps/web` | exit 0 |
| `pnpm lint:oxlint`, `pnpm check:i18n`, `pnpm check:frontend --changed origin/goat2` | exit 0 |
| `pnpm check:ratchets`, `pnpm check:parity` | exit 0 |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |
| `node apps/web/scripts/check-entry-bundle.mjs` | passed, budgets unchanged. Bots first frame 2,587,555 B gzip of 2,590,000 |
| `vitest run --project browser` for `bot-home`, `composer`, `timeline`, `components/chat`, `threads`, `requests`, `dock`, `composerUploads` | 305 passed |
| `vitest run --project unit` for `composer`, `bot-home`, `app`, `components/chat`, `timeline` | 1,957 passed, 1 failed (`ProofTimelineCard`, below) |
| `vitest run --project unit`, all of `apps/web`, on `f40743f0c6` | 9,587 passed, 9 failed, 3 skipped |
| `pnpm test` in `packages/goat2-client`, on `c32beb3147` | 3,369 passed |

Of the 9 unit failures, 3 were timeouts in `SidebarOrganizePopover.test.tsx` and `sidebarShowMoreReset.test.tsx` on a loaded
machine and pass when run alone. The other 6 are in `developerSettings.test.tsx` (4), `ProofTimelineCard.test.tsx` (1) and
`liveVoiceV2.test.ts` (1). The same three files also have 6 failures on the base `b1ce71ef16`. This branch changes none of them.

The tests added for each review finding fail without its fix and pass with it.

NOT RUN: a live host, a second machine or a Pool. Hosts and remote cards are test doubles.
NOT RUN: a screen reader, the packaged desktop app, and the browser suites outside the folders above.
NOT RUN: the opt-in CI jobs.

## Open Gaps
- "Replied to", the paused bot exchange, "Waiting on" and delivery states wait for explicit host fields. Nothing is guessed.
- Acknowledgement-only messages still show, because the host does not mark them.
- With localStorage full, a draft over 16 KB without a large paste, readdressed just before a reload, is not restored.
- An image whose send was refused and then succeeded on Retry can show as unavailable until its own Retry is pressed. The bot
  still receives it. The cached preview failure (`assets/assetUrls.ts`) should clear when the message is accepted.
