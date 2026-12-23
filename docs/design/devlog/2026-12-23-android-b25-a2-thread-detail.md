# Android Beta .25 lane A2: thread detail, composer, links and the outbox

## Goal

In a thread on Android, a mention is a chip and never its address, links open inside the app where a screen for them exists, the
controls that led nowhere work, and an answer or a message is not lost or repeated while its computer is away.

## Baseline & audit evidence

Branch `goat2_android_b25_a2_thread_detail`, from `a609bec603` (`pr/android-native-beta24`). Findings are reported by the brief and
by three later audits the coordinator sent (composer tokens, in-app links, `BT-08`). Causes below were confirmed by reading the code
at `a609bec603`.

| Finding | Cause at `a609bec603` |
|---|---|
| Owner report, CT-08 | A thread mention was a Markdown link inside the text field. A backtick in the thread's title made the whole link count as code, so the field showed it raw and the send lost its record |
| CT-13 | `ThreadComposerBar` took `onSelectionChange`, and nobody passed it. A suggestion replaced text at the end of the draft |
| D1-NEW-01 | `canTurnIntoProject` was derived from the card, though the computer has no command that moves a thread into a project |
| D1-NEW-02 | The leading `/` of an absolute path was dropped |
| D4-NEW-01 | Only `goat.json` was read, never the scripts saved in GOAT |
| N-02, RP-05, D1-NEW-06 | The setup card waited for a `preparing` run. The computer only sets `card.workspace.preparation` |
| N-03 | Merge back waited for `launchedBy.kind == "fork"`. The wire only has `launch` and `promotion`; a fork is `card.forkedFrom` |
| D5 | An unreachable computer behind the hub, a timeout and a closed connection counted as refusals; a failed outbox read as an empty outbox |
| D4-NEW-13 | An input from `system` was dropped, also when a schedule had sent it |
| RP-11 | `text_append.offset` was ignored for answers, and `resync_item` had no caller |

## Decisions

- **Mentions and review comments.** The draft keeps its links and `<review_comment>` blocks, because saving, sending, context records
  and the diff viewer read them there. The field only gets the words. References come after the words once the draft is edited.
- **Links.** `RichContentScope.onOpenWebLink` is filled in by `ProvideRichContent`, so threads, bot chats, live HTML and static HTML
  previews share one opener. A pull request or issue opens in the app when a project on that computer has its repository.
- **`localhost`** in a message is the thread's computer. Over a direct route the address is rewritten. Over a relay the app says where
  the page runs, because a relay carries no web pages.
- **Work locally** follows iOS: read the waiting files, cancel the setup, start a new thread in the project folder. A start whose answer
  got lost is repeated under the same request id.
- **Answers to requests** end only when the computer decided against them. The core gives up after five attempts, so an exhausted answer
  is queued again and retried every minute while the connection lasts. Messages of that thread wait behind it.
- **Saved scripts** replace those of `goat.json`, as on the computer. With the project's file actions turned off nothing of the file is offered.
- **Another provider picked during a turn** waits for its end, with "Switch now" beside it, as on the web.

## Known limits

- `pullRequestLinksOpenInApp` is a client setting of the web app that Android does not have, so its default (on) always applies.
- `GoatRoute.PullRequest.host` and `navigationUrl` are filled in for links, but the pull request screen does not read them yet.
- The New Task screen does not take a drop. Its files belong to another lane, so the pane no longer invites one there.
- An image over 10 MB picked in a bot chat is still refused (NQ-05). That screen belongs to another lane.

## Verification proofs

PROOFS

## Open gaps

GAPS
