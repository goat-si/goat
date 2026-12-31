# Browser input that waits for a moving target

A click went to the point where its target was when it was looked up. In a drawer that slides in, that point belonged to
something else by the time the mouse was pressed. Base: `0bcbb62fd1`.

## Decisions

- Before it scrolls to the target, an input asks the page script `settle_target.js` whether a running animation or
  transition of the browser carries the target: one of the target itself or of what is around it, also through shadow
  roots and frames of the same site. When there is none, the script answers at once.
- Otherwise the script measures three frames. The target is slow enough when a click at its middle would still hit it
  25 ms later, or when it moves less than 8 px in that time. Which animation runs, and for how long, does not matter: a
  button that pulses, a link in a slow drift and a button in a toast that leaves later are clicked after that look. An
  animation that has not begun shows its first position, so the look starts when it has.
- A target that is too fast is waited for. The wait lasts at most three seconds, at most half of the time that is left,
  and for a click at most its own `timeoutMs`, with 150 ms for a look when that is used up. Then a click, or the click
  that focuses a field, is refused as `field_mismatch`, and nothing is pressed. A hover or an end of a drag waits at most
  one second and then goes on, as before.
- From the scroll on, an input does what it did before. Nothing is added between the scroll and the press, because pages
  react to a scroll: a bar slides in, or a list draws other rows into the same elements.
- An input by ref that had to wait, for a fast target or for a layer to leave, compares what the control says, and the
  texts of its row, with what they were before. It is refused as `stale_reference` when the control says something else,
  or when texts of the row went and others came. Texts that only came or only went are a row that loads. Counters such
  as "5s ago", "in 0:30", "45%", "12 MB" or a last "(5)", and the words of a layer over the control, do not count. An input
  that did not wait compares nothing.
- The row is the box around the control that has another box of its kind beside it with such a control inside. Without
  one it is the dialog, article, list item or table row around the control.
- The document is compared when the target has its point. The input is refused as `stale_reference` when it is another
  one. The browser module already bound a waiting click to its element and document between two tries.
- A dialog that opens during the wait ends the input as `dialog_open`, and nothing is pressed.
- A try of a waiting click that only scrolled does not make the outcome of the next try unknown.

## What earlier versions got wrong

Two reviews each failed `aa4efd4e6e` and `e8a5a3d13f`. The first waited for every finite animation to end, so a banner with
a slow zoom took six seconds and the button of a toast was gone. The second also looked again two frames after the
scroll. In that time a bar slid over a link, and a list drew other rows into the same elements. Both compared the row of
clicks that had hardly waited, so text that kept changing refused them, and neither found the row when it had two
buttons that say the same. The wait after the scroll is gone, and the comparison needs a real wait now.

A test that failed now and then showed that an animation which has not begun was taken for a target that stands still.

## Evidence

- In real Chrome, a click on one of 60 narrow buttons in a sliding drawer reaches that button. A button in a toast, one
  that pulses, a link without a height in a slow drift and one that a bar slides over after the scroll are clicked, all
  four within 2.5 seconds. A button that keeps jumping is not clicked. A dialog ends the wait
  (`a_moving_target_is_clicked_where_it_stops_or_not_at_all`).
- A waiting click by ref reaches no other row, also when the row changes during an animation, no renamed control and no
  other document. It still arrives when a loading layer leaves its row, a percentage changes and the other row goes
  (`a_waiting_click_by_ref_never_reaches_another_row_or_document`).
- With a browser that reports a new document while the target is scrolled into view, nothing is pressed
  (`an_input_never_reaches_the_next_document`).
- Eleven parts were switched off one at a time, and each time a test of this list failed: the comparison of the row, of
  the control's words and of the document, leaving out the words of a layer and percentages, telling a row that loads
  from another one, comparing for refs only, the wait itself, the third frame, the 8 px and the end at a dialog.
- The two tests of moving and waiting clicks passed 50 times in a row with every core busy.
- `a_click_with_a_timeout_waits_for_the_covering_layer_to_leave` is part of the test of waiting clicks now.

## Limits

- Only animations and transitions of the browser that carry the target count. A target that a script moves frame by
  frame, or that something beside it pushes away, is not noticed, as before. The same holds for an animation in a frame of
  another site around the target, for one that a page starts when it is scrolled, and for one still in its delay.
- A row that changes one of its words during a real wait, as from "Saving" to "Saved", is taken for another row. The input
  is refused, and nothing is pressed.
- A row whose old texts go without new ones, or that differs from the next only in a counter, is not noticed. Neither is
  one in a grid whose controls have no box of their own, or one around a shadow root.
- An input makes one more call to the page. A target that an animation carries costs about three frames.
- Desktop has its own input code and does not use this script.

NOT RUN: Desktop and attached Chrome by hand.
