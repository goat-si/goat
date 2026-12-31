# Verified select, replace and paste in browser tabs

Base: `c848569e7cc9d16137daf725c993d64546892985`. Three stacked PRs. This entry grows with each.

## Problem

An agent that picked an option was told "ok" even when the page put the old option back. A label that fits two different
options silently took the first. A desktop from before this work ignores `replace` and would add to a field's text.

## Part 1: select, and a capability for field writes

- `select_option_by_id.js` runs in three calls: focus, choose, and a read-back after 50 ms. Both browser engines run this one
  script. A dialog the page opens stops the calls after it.
- Until the focus goes out, a refusal means that nothing was sent. After it, every failure is `lost_channel`. When the page
  leaves with the choice, as a menu that navigates does, the answer is `ok` without a claim about the list.
- `index` counts every option from 0, as `HTMLSelectElement.options` does, at the time of the call.
- An option that is itself hidden or disabled is refused. A list hidden behind a styled widget still takes a choice.
- A desktop that did not list `browser_field_writes` gets no `replace`, no `index` and no paste. The host refuses with
  `unsupported_op` under the lock that queues the frame. The desktop lists it only in the last part.
- `paste` and `collect` count as effects. `extract` and `collect` stop when the person takes the site away.

## Part 2: replace

- `replace_field.js` runs in three calls: it judges the field before the click, selects all of it after the click, and reads it
  back after one insert. Both browser engines run it, each with its own rules for what a secret field is.
- Text goes out only while the clicked field has the focus, holds no secret and is selected whole. A listener checks this again
  as the insert arrives, and cancels it when the page moved the focus or the selection.
- A field that kept its text, was emptied, or holds the new text beside the old answers unknown. A field that cut or formatted
  the text answers ok with `matches: false`.
- Code editors, and editors that hold a field or another editor, are refused.

## Part 3: paste, and the capability

- `paste_virtual.js` hands the page a paste event that carries the text. The system clipboard is never read or written.
- A page that puts the text in, or cancels the event and changes its content, has taken the paste. Any other gets one plain insert, under the same
  checks as a replace. A page that cancels the event and changes nothing answers unknown.
- The helpers that find and judge a field are one file for replace and paste, `parts/field_target.js`.
- The old Desktop paste path had no caller outside its tests and is gone.
- The desktop now lists `browser_field_writes`, so `replace`, select by index and paste reach it.
- An input op answers `dialog_open` at once while a dialog is open. It used to wait for its whole deadline and answer `expired`.
- Follow-up: when the Chrome extension refuses the first step of a replace or paste, the agent hears `unavailable` and not the
  extension's own reason. `OpError` in `crates/goat2-host-screen/src/direct_cdp/tab.rs` does not carry it. Nothing is sent then.

## What changes for an agent

- `tab_paste` pastes text at the caret, or into a target it clicks first. With `html: true` the text is HTML.
- `type_text` takes `replace: true` with an element or a selector, and then says whether the field holds the new text.
- `select` focuses the list first.
- A list the page puts back answers unknown, and the tab wants an observation before the next change. This includes a menu
  that acts and then resets itself.
- A label alone that fits options with different values is refused as `ambiguous_option`.
- In `values`, an exact value goes before a label.

## Decisions

- "ok" means that the choice held for 50 ms. A page can still change it later, and nothing is retried. The same options with
  new labels count as held, because a language menu translates itself.
- A choice in a frame that is already gone, and a browser or tab lost or loaded again after a crash during the read-back,
  answer `lost_channel`.
- No step cancels a pending file chooser: only an upload sets one, and its guard clears it before the tab is free again
  (`crates/goat2-host-screen/src/direct_cdp/ops_upload.rs`).

## Verification

- Direct engine: `cargo test -p goat2-host-screen --lib -- direct_cdp::ops_input screen::relay` in Chrome 157 with its sandbox
  on, 82 passed, none skipped.
- Desktop unit tests pass. The four suites that need a full Chrome ran on macOS in Chrome 159 at `63172e5a87`: 38 of 39
  passed. The other one, "does not count a layer that went away before the click as the click's effect", fails at the base
  commit too.
- The tests for a torn frame and for a dialog on focus were seen to fail with their fix taken out.
- NOT RUN: a packaged Desktop app.
