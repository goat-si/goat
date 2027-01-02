# 71 Inbox: what reaches the person, and when it leaves

Status 2027-01-02: this is the 2026-11-29 audit. Of the gaps in §9, I-1 to I-5, I-9 and I-11 have since been built; the others were not re-checked.

Audit 2026-11-29 of GOAT v1 (`~/Developer/goat` `origin/dev` `916b5ccc1b2`) against `goat2` and the PRD
(`part2/bot.md` §4, `ux.md`). Rule above everything: follow v1 unless a written GOAT 2 decision differs. Where they
disagree and no decision exists, the item is listed under **Owner decision needed**, not decided here.

The inbox is the **list** of things waiting for the person. It is never the place to answer: opening an item lands on
its thread with the needs-you dock open at the composer (PRD `ux.md` dock table, owner rule 2026-11-29).

## 1. Sources: what becomes an inbox item

| Source | Inbox item? | v1 kind | Owner (who may answer) | Dedupe key | Leaves the inbox when |
|---|---|---|---|---|---|
| Engine approval: command, file read, file change, MCP elicitation, permission | **Yes** | `pending_request`, `humanRequired: true` | person (parent agent first, see §3) | `pending:<threadId>:<requestId>` | request resolved (answer, or Cancel on an approval), expired, or withdrawn by the engine / run end |
| Engine question (`user_input`) | **Yes** | `pending_request` | person, or parent agent if it may answer | `pending:<threadId>:<requestId>` | answered; a question closed with Cancel counts as **withdrawn**, not answered |
| Agent decision (`decision.request`, GOAT 2 `goat_ask` decision) | **Yes** | `decision` (durable) | person; a parent agent with the required profile | decision id | answered, `expiresAt` passed (`expired`), or withdrawn by the asking thread / owner |
| Agent question (GOAT 2 `goat_ask` question) | **Yes** | same row as an engine question | as above | `pending:<threadId>:<requestId>` | answered or dismissed (dismissed = withdrawn, which the asker reads as no) |
| Durable approval handoff (approval moved to the person, also across machines) | **Yes** | handoff in the decision feed | person | handoff id | answered or the handoff closes |
| Child thread's open request | **Yes, as the child's own item** (no copy on the parent) | `pending_request` with `from.parentThreadId` | parent first while its wake is live, else person | the child's key | as the child's item |
| Sign-in needed (`AuthRequired`, provider login) | **Bot needs-you + attention event**, not a decision row in v1 | needs-you `sign_in` | person | `sign_in:<askedAt>` per task generation | the sign-in completes or the task ends |
| Secret / one-time code request | **Yes** (Paper I3) | v1 `SecretRequestCard` in the thread; GOAT 2 has no request kind yet | person | request id | answered or withdrawn |
| Usage limit hit | **Bot needs-you strip only** (no attention event, no notification) | needs-you `usage_limit` | person | per task | limit clears or task ends |
| Run settled `unknown` (GOAT 2 `resend`) | **Owner decision needed** (§7) | none in v1 | person | `resend:<runId>` | resent or dropped |
| Progress lines, acks, results, finished / failed work, FYI reports | **No** | attention `finished` / `failed` only | - | - | - |
| Remote launched-thread reports (`progress` / `completed` / `failed` / `needs_input`) | **No** (they go to the origin agent's next turn) | `RemoteReportInbox` | origin agent | report id | consumed |

Only **open** items are listed (v1 client `decisionInbox.ts` `listedFeedItems`: open, and either a projected request
or a durable decision from a thread). Answered / expired / withdrawn ones appear only in Settings › Decision inbox
when "Show answered and expired" is on.

v1 sources: `packages/contracts/src/decisions.ts:9-60,133`, `apps/server/src/goatclaw/DecisionInbox.ts:220-233`
(expire), `:326-384` (projection, status mapping, `humanRequired`), `:406-424` (request kinds listed),
`:567-584` and `:857-885` (withdraw), `apps/server/src/channels/channelWaitingTasks.ts:47-71`,
`packages/contracts/src/channelWorkerObservation.ts:44-75`, `apps/server/src/channels/channelBotAttention.ts:58-94`,
`apps/server/src/remoteReports/RemoteReportInbox.ts`.

## 2. Who must answer (`humanRequired`)

- Every provider approval needs a person (`DecisionInbox.ts:338-344`): an agent can never approve it for the person.
- A question needs a person when answering it would exceed the asking thread's dispatch-mode limits; otherwise an
  agent with the right profile may answer it.
- Silence never approves: an unanswered item just stays open (`DecisionRouting.ts:84-86`).

## 3. Parent-first routing (v1)

A child thread's item is routed to the thread that launched or delegated it **first**, but only while the wake sent
to that parent for this item is queued or running and the parent may answer it; every other open item is the
person's (`apps/server/src/goatclaw/DecisionRouting.ts:84-86,211-241`). The parent can `decision.escalate` it to the
person. The inbox still lists parent-routed items, marked "<parent> is handling this first. You can still answer."
(`apps/web/src/components/decisions/DecisionInbox.tsx:240`).

## 4. Ordering

- Server lists newest first (`goatclaw/decisionOrder.ts:6-14`: `createdAt` desc, then source, thread, request).
- The inbox screen shows the **person's items before parent-routed ones**, then **oldest first**; items the person
  skipped go to the end in skip order (`packages/client-runtime/src/state/decisionInbox.ts:276-294`).
- The needs-you dock in a thread shows one request at a time, approvals before questions, oldest first.

## 5. Counts and dots

- Inbox / rail count = open listed items **routed to the person** (`decisionInbox.ts:398-416`); parent-routed items
  are listed but not counted.
- Per bot: "Needs you · N" over that bot's waiting asks, newest shown first, "Showing the newest n of N"
  (`apps/web/src/components/goatBot/GoatBotNeedsYou.tsx`).
- GOAT 2 card: `openAsks` = the thread's open requests except kind `resend` (store fold). `unread` is separate: the
  newest line not from the person is after `lastReadSeq` (`~/.goat2/ui-state.json`, owner decision 2026-11-29).
- Visual (PRD `ux.md`): rail shows a black count; the amber `--signal-needs` dot marks "needs you" on faces, tiles, rows and
  inbox rows, and the blue `--signal-unread` dot marks unread (`DESIGN.md` §4.3).

## 6. Notifications (OS)

- Attention events are written only for **newly opened asks** and **terminal results** of a bot's work
  (`channelBotAttention.ts:102-138`): kinds `question`, `approval`, `sign_in`, `failed`, `finished`. Usage limits
  produce none.
- Dedupe: event id = task + generation + `kind:identity` (`ON CONFLICT DO NOTHING`); approval identity is
  `[host, threadId, requestId]`, sign-in identity is the asked-at time. Kept 7 days, at most 500 per owner.
- Setting `goatBotAlerts`: `needs_you` (**default**), `needs_you_and_results`, `off`
  (`packages/contracts/src/goatBotSessionRouting.ts:8-10`). `needs_you` drops `finished` / `failed`
  (`packages/client-runtime/src/goatBot/attention.ts:43-45`).
- Shown only when the person is not already looking at that bot's task (window visible and focused on it), only with
  notification permission, one per event (tag `<environment>:<eventId>`, sequence never repeats)
  (`apps/web/src/components/goatBot/GoatBotAttentionNotifier.tsx:23-58`).
- Title: "<bot> has a question" / "needs approval" / "needs you to sign in" / "couldn't finish" / "finished"
  (`attention.ts:32-41`). Clicking opens the bot's task with the request.

## 7. Persistence and restart

- Durable decisions and agent asks (`run_id: null`) survive restart and stay answerable (GOAT 2 lane C 3c, E-CONT).
- Engine-native requests close at restart (v1 capability `pendingRequestsSurviveRestart: false`); they leave the
  inbox as withdrawn, and the run settles as `interrupted` or `unknown`.
- An item whose thread is deleted leaves the inbox; an archived thread's open item stays until closed.

## 8. Multi-machine

v1 lists items of every connected environment (`DecisionItem.from.host` / `environmentId`); an unreachable host is
reported in `unavailableHosts` and its items show as waiting, not removed. Remote children's needs are read from the
stored dispatch observation, never by opening SSH at reconcile time (`channels/channelRemoteChildNeeds.ts:1-6`).
GOAT 2 Part 2 is local only; remote items come with the remote-machines design.

## 9. Gaps vs current goat2 (origin/goat2 + unmerged `goat2_bot_runtime`)

| # | Gap | Owner |
|---|---|---|
| I-1 | No inbox list / feed command for the UI (v1 `DecisionFeed`: all open items + routing, pushed on change). `decision.list` exists only as an agent MCP tool (P2-E branch) | C (frame), E/P2-E (host) |
| I-2 | Attention events are typed (`attention.rs`) but nothing writes them; no attention feed, no OS notifications, no `goatBotAlerts` setting | P2-E (write + feed), F (notifier), C (settings field) |
| I-3 | No secret / one-time-code request kind (Paper I3, v1 `SecretRequestCard`) | C, E, F |
| I-4 | No `usage_limit` needs-you (v1 `ChannelTaskNeedsYouKind`); GOAT 2 only has the turn-item kind | C, P2-E |
| I-5 | Expiry: `DecisionItem.expires_at` exists but nothing expires items (v1 `DecisionInbox.ts:220-233`) | P2-E |
| I-6 | GOAT 2 keeps only open items (`decision.list`), so there is no answered / expired / withdrawn history (v1 Settings › Decision inbox "Show answered and expired"). When added, a question closed with Cancel maps to `withdrawn`, not `answered` (v1 `DecisionInbox.ts:366-373`) | P2-E, F |
| I-7 | `humanRequired` for questions ignores dispatch-mode limits (P2-E sets it for approvals and sign-in only) | P2-E |
| I-8 | P2-E still keys agent asks on an `ask_` id prefix (`bot/asks.rs:28-31`), against the owner ruling (runId null / typed field) | P2-E |
| I-9 | Parent-first routing and `decision.escalate` not carried (P2-E: "reaches the person at once"); counts would then include items v1 hides | see Owner decision O-1 |
| I-10 | Inbox ordering (person first, oldest first, skipped last) and the "parent is handling this" note not specified for the UI | F |
| I-11 | Notification must be suppressed while the person is looking at that thread; no rule in GOAT 2 yet | F |
| I-12 | Deleted thread → its open items must leave the inbox; archived → stay | E |

## 10. Owner decision needed

- **O-1 Parent-first routing.** v1 asks the parent agent first while its wake is live and hides those items from the
  person's count; P2-E sends every child ask to the person at once (the parent may also answer). Keep v1 or keep
  P2-E's simpler rule?
- **O-2 `resend` in the inbox.** A run settled `unknown` waits for the person (resend or drop) but is excluded from
  `openAsks` and has no v1 counterpart. Count and list it, or show it only in the thread?
- **O-3 Sign-in in the inbox.** v1 shows sign-in only in the bot's needs-you strip and as a notification, not as a
  decision row; the PRD inbox (I1-I4) lists sign-in / code items. List them in the inbox?
- **O-4 Blue dot meaning.** PRD `part2/bot.md` §4 says the blue dot is "unread or decision waiting"; `ux.md` says it
  marks "needs you". v1 separates unread from needs-you. One meaning or two marks?
- **O-5 Default alerts.** v1 default `needs_you` (results never notify). Keep for GOAT 2?

## Owner decisions (2026-11-29, design owner; Jun may override)

- **O-1 Parent-first routing: keep v1.** A child thread's ask goes to its parent agent first while that parent's wake
  is queued or running and it may answer; the parent can answer or `decision.escalate`. While parent-routed, the item
  is listed with "GOAT is handling this first" and is **not** counted. Silence never approves; when the parent's run
  ends without answering, the item routes to the person and is counted.
- **O-2 `resend` (run settled unknown after restart): listed and counted.** Only a person may resend or drop it
  (GOAT 2 never re-sends automatically), so it is a needs-you item ("Resend or drop?"). It stays outside `openAsks`
  (engine requests) but counts in the inbox and rail number. GOAT 2 addition, no v1 counterpart.
- **O-3 Sign-in and one-time codes: inbox rows (PRD I3).** A bot blocked on a sign-in or a code cannot continue
  without the person, so it is listed and counted like a question, and it docks at the composer of the waiting
  thread. Deliberate difference from v1 (strip + notification only); notification rule unchanged.
- **O-4 Blue dot = needs you only.** Unread is shown as a bold row/label (v1), never as the blue dot. `bot.md`
  wording ("unread or decision waiting") is superseded. Superseded itself on 2026-12-24: "needs you" is amber and
  unread has the blue dot (`DESIGN.md` §4.3).
- **O-5 Notifications: keep v1 default `needs_you`.** Finished/failed work notifies only with
  `needs_you_and_results`; `off` sends nothing; no notification for the thread the person is looking at.


> **2026-11-29 implementation note:** I-11 (no notification for the thread being viewed) is implemented in `apps/web/src/notifications` (P5-N). GOAT 2 default: thread notifications ON (banner) for needs-you events, results opt-in, sound off; deliberate delta from v1 (`settings.ts:278` default off).
