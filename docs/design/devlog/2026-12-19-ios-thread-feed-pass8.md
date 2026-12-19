# iOS thread feed, parity pass 8 follow-up

Lane S7, branch `goat2_nt_ios_s7_feed_pass8` from `goat2_native_ios_trunk` `49640fb07ab6` (holds #6617). RN reference:
`origin/goat2` `apps/mobile/src/**`. Ruling: the client hands over values and the screen makes the text, as RN does.

## Live-data rows

| Row | RN | Native |
|---|---|---|
| L8-01 (P0) message time | The footer formats `createdAt` (user) or `updatedAt` (reply): today the time, this year month/day + time, else with the year (`thread-feed/renderMessageEntry.tsx:80`, `messageTimestamp.ts:63-75`) | `ThreadMessageItem.createdAt` / `updatedAt` (`Date?`) and `ThreadMessageTimestamp`; `timestampLabel` is never shown in the feed; the phone's own states are `ThreadMessageLocalTime` (`.sending` "Sending…", `.now` "Now"). No date means no time, never the host's raw string. |
| L8-04 (P0) duplicate approval | One pending approval per request (`client-runtime threadDetail.ts:764-796`) | `ThreadPendingRequests` keeps one card per `decisionID` (the first copy); a copy resolved anywhere settles it. Same for questions. |
| L8-05 (P0) fold without feed items | Non-message items become work rows with run and time (`lib/threadActivity.ts:1881-1995`), folded under "Worked for …" (`:878-1021`) | The messages-only path turns every `.tool` message into a work row and uses the messages' host times; when every message has one, the fold shows its duration. |
| L8-07 (P2) subagent status word | `rowStatusLabel` (`threadAgentsPresentation.ts:54-73`) | Worded from `ThreadFeedSubagentStatus`; the stored `statusLabel` is gone; `.stopped` became RN's `.cancelled` and `.interrupted`. |
| L8-08 (P1, feed half) row labels | `itemSummary` words rows from the item's type and fields (`lib/threadActivity.ts:380-450`; command verbs `goat2-client work-log/presentation.ts:44-91`; read/search `shared/toolActivity.ts:683-715`) | `ThreadFeedActivity.displayLabel`: the host title first, else "Ran/Running/Failed <command>", "Changed N files", "Read <path> +N more", "Searched <query> in <target>", "Searched the web", "Approval requested", …; `label` is now the host's title only. New fields `searchQuery`, `searchGlob`, `searchTarget`. |
| Preview data | | The preview client sends dates, no worded times, no worded row labels, no subagent status words. |

### Fields the live client maps (M3-INT half)

- Message times: `ThreadMessageItem.createdAt` ← `created_at_ms`, `ThreadMessageItem.updatedAt` ← `updated_at_ms` (milliseconds since
  1970). Leave `timestampLabel` empty.
- Workspace root: `ThreadDetailSnapshot.workspaceRoot` ← the thread's working directory.
- Work entries, best: fill `ThreadDetailSnapshot.feed` (`ThreadFeedSource`) with one entry per turn item: messages as
  `ThreadFeedMessage(item:runID:createdAt:updatedAt:)`, other items as `ThreadFeedActivity` with `id`, `createdAt` (item `startedAt` ??
  `updatedAt`), `runID` (turn id), `kind` (item type), `lifecycle` (item status), `label` = the item's own `title` (empty when none),
  `callText` = the command or call input, `detail` = output, `exitCode`, `changedFiles` (edited or read paths), `lineCounts`,
  `searchQuery` / `searchGlob` / `searchTarget` for searches, `subagent` with its `status` value; and `latestRun` (`runID`, `status`,
  `startedAt`, `completedAt`, `turnEnded`).
- Work entries, minimum (messages only, as today): send each non-message item as a `.tool` `ThreadMessageItem` whose `body` is the
  call line, with `createdAt` set. The fold then reads "Worked for <duration>"; it cannot name run boundaries or word rows by type.
- Approvals: one `inlineApproval` per runtime request (`decisionID` = request id), titled from the request kind; keep approval turn
  items as work rows. Do not set `requiresBiometricApproval` on thread approvals (no-Face-ID ruling).

## Screen rows

| Row | RN | Native |
|---|---|---|
| P8A2-01 (P0) web PDF, audio, documents | Previewed in the app (`lib/markdownMedia.ts:26-36,71-120`) | `ThreadFeedLinkTarget.web`: images and video open the viewer; PDF, audio, documents (csv, tsv, doc(x), xls(x), ppt(x)), SVG/ICO and AVI/MKV/OGV draw as plain text that stays in the app (no native viewer yet: Files lane PR 2); other pages stay links. |
| P8A2-02 (P0) menu "Open in file viewer" | The menu's open goes through the tap handler (`useThreadFeedMarkdown.tsx:389-390`) | `ThreadFeedLinkMenu.Action.open(href:)` runs the same routing as a tap; it is omitted when a tap opens nothing (a PDF with no viewer). |
| P8A2-03 (P1) | Per-link menus in selectable text (`SelectableMarkdownText`); `resolveFileLinkPath` refuses climbing relative paths (`features/files/filePath.ts:50-79`) | A body paragraph with link menus draws in `ThreadSelectableProseText` (`UITextView`): selectable text, tap opens, long-press on a link shows its own menu (`UITextItem` menu API). A relative path that climbs above its start has no menu. Not ported: file "Save or share" (no workspace file download in the client) and skill menus (no native skills list). |

## #6617 review P2s

- Workspace root: `ThreadDetailSnapshot.workspaceRoot` reaches the feed (`threadWorkspaceRoot`); the client maps it.
- Loopback media: a media URL on a loopback host is text (no host routing on the phone); a loopback image embed shows its alt text.
- Web image actions wait for the image (`ThreadMediaLoader.actionURL`); "Retrying image…" lasts until the image draws or fails.
- `ScriptedMemoryClient` closes on a timed-out wait, so a late request fails instead of leaving its caller waiting.

## Review

Independent review (codex gpt-6.1-terra xhigh, macbookpro2) on `aca196c164`: PASS, no P0/P1. P2 dispositions:

- A web video's Save or share stayed disabled (only images report a load): fixed, `actionURL` waits only for web images; test.
- Link menus were keyed by the raw href and looked up by the percent-encoded URL, so a non-ASCII path lost its menu in the
  text view: fixed, both use `ThreadFeedLinkMenu.lookupKey`; test.
- An inert workspace PDF or audio link in the selectable text view has no link attribute, so its copy-path menu cannot show:
  open; it goes away when the PDF and audio viewers from #6651 make those links live (next feed PR).
- `~/` and Windows absolute paths resolve as relative to a POSIX root (RN `features/files/filePath.ts:68-78` expands home and
  recognizes Windows roots): open, fix forward.
