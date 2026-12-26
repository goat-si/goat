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
- When the context has the text that the summary begins, goes on after it and is not cut itself, the context is shown as the
  request and can be approved. The cut summary is not shown above it.
- Both texts are compared as the host sent them. An older host can cut right after a space, and the trimmed title would be one
  character under the limit.
- An item text from which the log left out the middle (blob/fit.rs) counts as cut too.
- A typed "yes" never approves a text that is not whole. A typed "no" still declines.
- A command longer than its box fades at the edge where more text follows (the existing scroll-edge-fade).

## Limits

- A summary of exactly 200 characters that was not cut is treated as cut, and so is a context of exactly 4,000. A context of
  2,000 characters or more that ends with an ellipsis of its own is too, because the host can cut at a space before the limit.
- An agent's own approval that an older host cut has no more text anywhere, so it can only be declined or answered with a message.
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
