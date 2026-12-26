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
- "May be cut" means a summary of 200 characters or more, unless the request's note repeats it and goes on whole, or a text
  from which the log left out the middle (blob/fit.rs).
- A typed "yes" never approves a text that is not whole. A typed "no" still declines.
- A command longer than its box fades at the edge where more text follows (the existing scroll-edge-fade).

## Limits

- A summary of exactly 200 characters that was not cut is treated as cut.
- An agent's own approval that was cut has no more text anywhere, so it can only be declined or answered with a message.
- Requests the host itself opens with a cut title keep their note as before. Computer use cards are unchanged.
- A command longer than its box still has to be scrolled. Approve does not wait for that.
- Notifications show the cut text without a mark. They have no answer buttons.
