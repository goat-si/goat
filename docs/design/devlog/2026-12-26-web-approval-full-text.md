# Web: approve a command only when all of it is shown

Date: 2026-12-26. Base: goat2 926720eed4. Branch: fix/web-approval-full-text.

## Problem

The host cuts the summary of an engine's approval at 200 characters without a mark (goat2-host-core engine_events.rs). The
whole command is only in the request's item. A person could approve a command whose end, such as `&& rm -rf /tmp/release`,
was not shown.

## What each place did on goat2

Tested with a command over 200 characters whose end matters.

| Place | Item loaded | Item not loaded |
|---|---|---|
| Thread, bot chat, worker panel, popout (one dock), also for a thread on another machine | Whole command | Cut text, no Approve, but nothing said that it was cut and nothing loaded the rest |
| Inbox, this machine | Whole command once the thread is read | **Cut title in the command box with Approve and Always allow on.** The whole text was a small note below, and it was missing when the request had a note of its own |
| Inbox, another machine | Whole command | Approve off, points to the thread |
| An agent's own approval (no item) | does not apply | **Cut text with Approve on** |
| Browser and desktop notifications | Cut text, no answer buttons | the same |
| A typed "yes" in a thread | Approves | The message box was locked |

## Change

- An approval whose text may not be whole can only be declined. It says "This text may be incomplete" and, when the request
  names an item, offers to load it with get_turn_item from the thread's own machine. The loaded item counts only when its
  id, its run and its kind are those of the request.
- The Inbox shows the prompt of the listed approval, as the dock does, with the answers that the engine takes.
- One rule for all apps says what may be cut (dock/approvalText.ts). A summary may be cut when it has 200 characters or more, as
  an older host leaves it, or when it ends with the ellipsis of a newer host (fix/host-long-question) and has at least 100. A
  short "Continue…" of an agent stays approvable.
- A context may be cut too: at 4,000 characters (older hosts), or from 2,000 on when it ends with an ellipsis (newer hosts cut
  at a space before the limit). Then the request can only be declined, also when its summary is short and whole.
- The context counts as the whole text only when the summary ends with the ellipsis of a newer host and the context begins with
  the summary's text and goes on. Then the context is shown as the request, without the cut summary above it. When the text
  stands later in the context, because the agent's detail had it already, both are shown.
- The context of an older host is never taken for the whole text. It is the agent's own detail, and could repeat the start of a
  command and go on with something else.
- Both texts are compared as the host sent them. An older host can cut right after a space, and the trimmed title would be one
  character under the limit.
- An item text from which the log left out a part (blob/fit.rs) counts as cut too, also when nothing stands before or after its
  mark, and so does one whose end Pi left out (toolInputSummary in pi-goat-mcp-extension.ts). The same holds for the reason.
- What Pi left out is nowhere, so nothing is offered to load. When the loaded item still lacks a part, it is shown with Decline,
  and the way to load it is gone.
- An item without a prompt shows the summary, and the rule for a cut summary decides.
- The Inbox list has no reason. It stands in for the thread's request only while the thread does not have the item.
- A typed "yes" never approves a text that is not whole, and never declines an approval. In a bot chat, and in a thread on
  another machine, it used to decline and go to the agent as a message. Now it stays in the message box with a hint. In a thread
  on this machine it still approves what is shown whole. When it cannot (several open requests, a quote, a file or comments with
  it, an older host), it stays too. A typed "no" still declines.
- The hint goes when the message changes, when the request is another one or when all of it is there.
- Typing folds the card and hides the placeholder of the message box. For an approval that is not whole, the folded line now
  says in the same words that a message declines the request.
- A command longer than its box fades at the edge where more text follows (the existing scroll-edge-fade).

## Limits

- An agent's own approval whose summary an older host cut can only be declined or answered with a message, also when its detail
  has the whole text.
- Whole texts that look cut cannot be approved: a summary of exactly 200 characters, or of 100 to 199 with an ellipsis of its
  own at the end, a context of exactly 4,000, or of 2,000 and more with such an ellipsis.
- Every other message still declines an open approval, as the message box says, also one that is not whole.
- Texts that are cut before they reach the web without one of these marks keep Approve until the host sends them whole: what
  Claude's engine cuts, and arguments of a screen script that end with "… (truncated)".
- Only approvals follow this rule here. A question or decision with a long summary still shows the cut text above the whole one.
- Requests the host itself opens with a cut title keep their note as before. Computer use cards are unchanged.
- A command longer than its box still has to be scrolled. Approve does not wait for that.
- Notifications show the cut text without a mark. They have no answer buttons.

## Merges

- goat2 at 22a04d5533: two conflicts. The imports in apps/web/src/inbox/InboxRequestCards.tsx keep both sides. The typed answer
  in apps/web/src/threads/thread-mode/ThreadColumn.tsx keeps the quoted message of goat2 and the check that the card shows all.
- fix/web-answer-summary-question, on a trial merge: one conflict, the same two import lines. Both stay.

## Checks

- NOT RUN after the merge: the whole test folders, the web build, the packaged app, a real engine, a real second machine.
