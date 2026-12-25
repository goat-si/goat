# Live Voice and Slack show and send only what is meant to leave

## Goal

A Live Voice model never hears a bot's or thread's working notes or raw engine directives. A live Slack answer never
shows a raw directive line. A voice call carries words of a chat that another linked machine holds only when the person
allowed every Google Workspace app for that voice vendor, because nobody here knows what such a chat holds.

## Baseline & Audit Evidence

Baseline `1636d966ec` (2026-12-25), read in the code. #7355, #7360 and #7359 landed during the work and are merged in.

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

- The directive rule is the one of #7360 (`leaf_directives.rs`, `leafDirectives.ts` and their shared vectors).
- Voice context leaves out messages with the phase `commentary` and strips directives per message, before the history limit.
  A message without a phase stays. The same rule is in the page and in the host's `context.rs`.
- Voice never quotes a card's excerpt. It does not say whether it is an answer, and a completed run can end with a working
  note (plan audit, round 1). A sibling chat is summarized with its last loaded answer, or with its title and state only.
- Slack: `settle` removes directive lines before inline marks. While a message is written it holds back a last line that has only
  spaces or a colon so far or that opens with `::`, until the line ends. Before that, a brace inside a value can make a
  directive look like prose, and Slack takes nothing back (code review, P1). `unshown`, the one step both Slack runtimes
  post through, gets the same rule. A line that has no words for a person after that is not posted, and the cursor still
  moves on.
- `collect_slack_scan_items` keeps every line as it is: a Hub matches its replies by position and exact text (plan audit,
  round 1). Hub replies for Slack pass `unshown` on the machine that posts them.
- Text of a linked machine's chat is withheld by default: title, branch, folder and messages. The chat counts as linked by its
  card, or by its key when the card is gone. Id, kind, status and machine name stay, so the person can still ask for its status
  and approve a message to it. The screen still shows the title.
- The host says in the start reply whether the page may quote such chats (`linkedChatsAllowed`, only sent when true). True
  needs consent for every Workspace app, also while no machine is linked, because one can be linked during the call. The
  plan first left this out, since the page had no answer to read. Round 2 of the plan audit asked for it once #7355 was in.
- The page takes a missing answer as no and asks anew for every session. The first items are built when the channel opens, so
  they follow the answer. What goes to the host in the start request is built before it and stays without such chats.
- A "thread finished" notice that waits for a quiet moment is worded when it is said, so it follows the answer of the session
  that hears it (code review, P2).
- The host watches the consent it told the page about and ends the OpenAI call when it is withdrawn. Text for Codex goes
  through the host, which checks each one.
- Phones do not get the field: they refuse a v2 start reply with a field they do not know, and they quote no chats.
- Chats of this host stay with the host's check from #7355: the call does not start, or ends, when one may not be quoted.
- `live_actions/reads.rs` is unchanged: its summaries go to the page's cards and to no voice model.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_voice_slack_hygiene` | voice and Slack hygiene lane | host, channels, web | see the pull request |

## Verification Proofs

- Failed before the fix, observed: 6 cases of `liveVoiceContext.test.ts`, the `context.rs` case, two `slack_agent` cases and the
  one-click Slack run `a_raw_directive_reaches_slack_neither_live_nor_later`. The review's directive with a brace inside a
  value failed at the commit that was reviewed.
- At `37cad2f27b`, merged with `goat2` at `8d09bebbef`. Rust: `goat2-host-channels` 514 passed, `goat2-host-speech` 225,
  `goat2-host-core` 766 (lib), `goat2-host-ws` 779, `goat2-host-slack` 46, `live_action_bridge` 10. `goat2-contracts` and
  `goat2-client-core` pass. Clippy for the whole workspace and all targets with `-D warnings` is clean.
- `goat2-host-mcp-dispatch`: 793 passed, 2 failed. Both are in `headless_browser_host_tests` and fail the same way on plain
  `goat2` at `674f29c5c5` on the same machine, where the headless browser refuses a tab.
- Web: 12393 unit tests and 4268 client tests passed. Typecheck, oxlint, ratchets, parity, i18n, linear regex, frontend layers,
  discipline and the entry bundle check pass without a raised limit.
- Plan audit: two rounds, four P1, all fixed. Code review: one P1 and one P2, both fixed, second round PASS.
- NOT RUN: a call to a real voice vendor, a real Slack workspace, two linked machines, and the browser test projects.

## Open Gaps

- After new Google data arrives in a chat of this host, or consent is withdrawn, the host notices within about a second. The
  page can push an update about 450 ms after a turn.
- Without consent for every Workspace app, a call about a linked chat knows only its state, also for people who never used
  Google.
- A browser tab still open from before the update refuses a v2 OpenAI start reply that carries `linkedChatsAllowed`, until it is
  reloaded.
- Commentary itself can still stream to Slack from coding threads. #7360 mutes the notes of bots.
- The TypeScript twin of the directive rule can drop one line break while `::\n::` is still being written. Settled text is not
  affected and Slack does not use it.
