# Live Voice and Slack show and send only what is meant to leave

## Goal

A Live Voice model never hears a bot's or thread's working notes or raw engine directives. A live Slack answer never
shows a raw directive line. A voice call never carries words of a chat that another linked machine holds, because this
page cannot know whether that chat holds Google Workspace data.

## Baseline & Audit Evidence

Baseline `1636d966ec` (2026-12-25), read in the code. Neighbours read with `git show`: #7360 at `dc2ebc9793`, #7355 at
`69925b64c7`.

- `apps/web/src/voice/liveVoiceContext.ts` `extractRecentTurns` and
  `crates/goat2-host-mcp-dispatch/src/live_actions/context.rs` `recent` take every assistant message, whatever its phase.
- Both also quote the text as it is, with `::name{...}` lines. So do the card excerpts in the web summaries and in
  `live_actions/reads.rs` (`thread.read`). A card's excerpt is the last assistant message, so during a run it can be a note.
- `crates/goat2-host-channels/src/slack_agent/mod.rs` `LiveText::settle` is the one place that turns received text into what
  Slack gets. It removes inline marks only. The outbox compares its line with that text, so both need the same rule, or the
  answer is posted twice.
- The page itself writes chat titles, branches, folders, excerpts and messages to OpenAI in four places: the first items,
  the updates, the tool answers and the "thread finished" notice.
- #7355 refuses or ends an OpenAI call when some chat of this host holds data OpenAI may not get. Its devlog names what is
  left: chats of linked machines, whose marks this host does not know.

## Decisions

- The directive rule is the one of #7360. Its files are taken byte for byte (`leaf_directives.rs`, its vectors,
  `leafDirectives.ts`, the parity pair and the shared client core that reads them), so either order of landing merges clean.
- Voice context leaves out messages with the phase `commentary` and strips directives per message, before the history limit.
  A message without a phase stays. The same rule is in the page and in the host's `context.rs`.
- Voice never quotes a card's excerpt. It does not say whether it is an answer, and a completed run can end with a working
  note (plan audit, round 1). A sibling chat is summarized with its last loaded answer, or with its title and state only.
- Slack: `settle` removes directive lines before inline marks, holds back a directive that is still being written, and holds
  back the spaces that open a line, because a directive may follow them. `unshown`, the one step both Slack runtimes post
  through, gets the same rule. A line that has no words for a person after that is not posted, and the cursor still moves on.
- `collect_slack_scan_items` keeps every line as it is: a Hub matches its replies by position and exact text (plan audit,
  round 1). Hub replies for Slack pass `unshown` on the machine that posts them.
- Text of a linked machine's chat is withheld from every voice route of the page: title, branch, folder and messages. The
  chat counts as linked by its card or by its key when the card is gone. Id, kind, status and machine name stay, so the
  person can still ask for its status and approve a message to it. The screen still shows the title.
- Chats of this host stay with the host's check in #7355. The page has no marks for them.
- There is no "allowed" branch yet. Neither `goat2` nor #7355 tells a page whether consent for `live-voice:openai` was given
  (the policy state has no such field), and a guess would leak. One function, `mayQuoteChat`, holds the decision.
- `live_actions/reads.rs` is unchanged: its summaries go to the page's cards and to no voice model.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_voice_slack_hygiene` | voice and Slack hygiene lane | host, channels, web | see the pull request |

## Verification Proofs

In progress.

## Open Gaps

- Until #7355 lands, a chat of this host that holds Google Workspace data can still be quoted to a voice model. After it, the
  host looks for new data once a second, and the page can push an update about 450 ms after a turn.
- A voice call says nothing about the content of linked chats, also for people who never used Google and also after consent.
  Follow-up once #7355 is in: the host answers `may_send_page_text("live-voice:openai", true)` in both start replies (not in
  `acceptedFeatures`), the page keeps it per session and builds its first items when the channel opens, and the host's call
  watch checks with linked chats included, so that a withdrawn consent ends the call.
- Commentary itself can still stream to Slack. #7360 mutes the notes that Codex names when they start.
