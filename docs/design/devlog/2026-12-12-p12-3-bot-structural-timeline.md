# P12-3 GOAT Bot structural timeline selector and live reply leaf

## Goal
On mobile, a GOAT Bot reply that streams plain text must not rebuild the bot timeline
(`buildGoatBotTimeline`) on every token. Only the reply's own row re-renders with the live text.
The timeline still rebuilds when a streamed change can change what it shows: the first nonblank
text of a reply, channel metadata (options, question ids, task links, reply keys), completion,
and any non-text change.

## Baseline & Audit Evidence
Baseline `origin/goat2` @ `fb8783cac077` (inferred from reading code):

- `apps/mobile/src/features/goat-bot/useMobileGoatBotSession.ts:756` reads raw
  `useThreadVisibleTurnItems` (`visibleTurnItemsAtom`), a new array per streamed token, and feeds
  it to `buildGoatBotTimeline` (`:830`), `goatBotReplyingSince`, `goatBotActivityTask`,
  `goatBotTurnsWaiting` and the work revision.
- `packages/client-runtime/src/state/threadDetail.ts:386` `timelineVisibleTurnItemsAtom` already
  holds items through text streamed into streaming assistant or reasoning items (ThreadFeed). It
  ignores only `text` and `updatedAt` (`STREAMED_TEXT_IGNORED_KEYS`, `:168`); channel metadata and
  `streaming` are structural.
- Text the bot timeline reads beyond `row.text`: `rows.ts` skips a blank reply
  (`item.text.trim().length === 0`); `goatBotReplyingSince` treats an unkeyed nonblank reply as an
  answer; `goatBotActivityTask` (`activity.ts:121`) copies the text of a task-tagged reply or status
  message into the footer; `itemCreatedAt` falls back to `updatedAt` when `startedAt` is null.
  Readers (`readers.ts:193`) read channel metadata only, never text.
- `hostShownKeys` (`useMobileGoatBotSession.ts:786`) depends on `historyProjection`, the raw thread
  atom, so while a send is pending it builds a new Set per token, which gives `pendingInputs` a new
  array and rebuilds the timeline anyway.
- Rows render `row.text` in `GoatBotTimelineRow.tsx` (reply cards, files, question card, long-press
  actions). `goatBotNotesRefreshKey` reads the last bot row's text length; `buildGoatBotFilesReplies`
  already blanks streaming rows.

## Plan
1. `threadDetail.ts`: export a pure `createGoatBotTimelineHold()` (next items -> held items) and a
   `goatBotTimelineVisibleTurnItemsAtom(ref)` family over `visibleTurnItemsAtom`. It holds while
   consecutive inputs differ only by text in items that stream before and after, with the same
   structure, and, for an assistant message, the same blankness (`trim() === ""`), a non-null
   `startedAt` and no `channel.taskId`. Each condition is an equality between consecutive inputs, so
   the held value relates to the latest input the same way (transitive), as the ThreadFeed hold does.
2. `use-thread-detail.ts`: `useGoatBotTimelineVisibleTurnItems(target)` and
   `useGoatBotReplyText(ref, sourceThreadId, itemId)` (reads `assistantMessageTextAtom`, null otherwise).
3. Session: read the bot hold; keep `hostShownKeys` identity while its contents are unchanged; expose
   `streamingReplySources` (item id -> source thread) from the held items (`streaming` is structural).
4. Row leaf: `GoatBotTimelineRow` takes `liveSourceThreadId`; a bot row with it reads its live text
   through `useGoatBotReplyText` and renders `{ ...row, text: liveText }`. The screen passes the source
   for streaming rows. The row keeps its component type, so completion does not remount it.

## Verification plan
- RED first: a session test that counts `buildGoatBotTimeline` calls across plain streamed tokens
  (base: one per token; after: zero), with the harness hold built on the real `createGoatBotTimelineHold`.
- Transition tests: blank -> nonblank reply, completion with final text, options or question metadata
  arriving while streaming, a task-tagged streaming update, null `startedAt`, a pending send whose
  projection changes per token.
- Atom tests in `threadDetail.test.ts`; a row test that a streaming bot row shows the store's live text
  over a stale `row.text`.
- Gates: client-runtime typecheck + tests, mobile typecheck + affected tests + reactCompilerCoverage +
  colorClassCoverage, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.

## Out of scope
`useMobileGoatBotFace`, `useMobileBotPreview` and `MobileBotPeek` also read raw items; they are left
as they are in this slice.

