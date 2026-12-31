# Browser input that waits for a moving target

A click went to the point where its target was when it was looked up. In a drawer that slides in, that point belonged to
something else by the time the mouse was pressed. Base: `24641117d7`.

## Decisions

- Before it scrolls to the target, a click, or the click that focuses a field, asks the page script `settle_target.js`
  whether a running animation or transition of the browser carries the target: one of the target itself or of what is
  around it, also through shadow roots and frames of the same site. When there is none, the script answers at once.
- Otherwise the script measures three frames. The target is slow enough when a click at its middle would still hit it one
  frame (16 ms) later, or when it moves less than 8 px in that time. Which animation runs, and for how long, does not
  matter: a button that pulses, a link in a slow drift and a button in a toast that leaves later are clicked after that
  look.
- An animation that has not begun shows its first position, so the look starts when those that were there at first have
  begun, and after 250 ms at the latest. A frame of another site that is out of view begins none, and a page may start
  new ones all the time.
- A target that is too fast is waited for. One try waits at most three seconds and at most half of the time that is left.
  A click with `timeoutMs` tries again until that is used up, with 150 ms for a last look. Then the click is refused as
  `field_mismatch`, and nothing is pressed.
- From the scroll on, an input does what it did before. Nothing is added between the scroll and the press, because pages
  react to a scroll: a bar slides in, or a list draws other rows into the same elements. A drag scrolls to its two ends
  one after the other, so neither end is waited for. A hover is not either.
- A click or a typed text by ref that had to wait, for a fast target or for a layer to leave, compares what the control
  says, and the texts of its row, with what they were before. It is refused as `stale_reference` when the control says
  something else, or when texts of the row went and others came. Texts that only came or only went are a row that loads.
  Counters such as "5s ago", "in 0:30", "45%", "12 MB" or a last "(5)", and the words of a layer over the control, do not
  count.
- The row is the outermost box around the control that has another box of its kind beside it with such a control inside.
  Two boxes are of a kind when they have the same tag and share a class, or have none. Texts in the boxes of other such
  controls do not count. Without such a box the row is the dialog, article, list item or table row around the control.
- The documents of the page and of the frame are compared when the target has its point. The input is refused as
  `stale_reference` when one is another. The browser module already bound a waiting click to its element and document
  between two tries.
- A dialog that opens during the wait ends the input as `dialog_open`, and nothing is pressed.
- A try of a waiting click that only scrolled does not make the outcome of the next try unknown.

## What earlier versions got wrong

- `aa4efd4e6e` waited for every finite animation to end, so a banner with a slow zoom took six seconds and the button of a
  toast was gone.
- `e8a5a3d13f` looked again two frames after the scroll. In that time a bar slid over a link, and a list drew other rows
  into the same elements. It also compared the rows of clicks that had hardly waited, so changing text refused them.
- `563e660aa8` waited without end for animations that never begin, as in a frame of another site out of view, and for
  ones that a page starts again on every frame. It still waited between the two scrolls of a drag. It took a box inside
  the row, as around "Morning" with its button, for the row.

Each of these came from a review that ran pages on the base and on the change.

## Evidence

- In real Chrome, a click on one of 60 narrow buttons in a sliding drawer reaches that button. A button in a toast, one
  that pulses, a link without a height in a slow drift and one in a box that a script moves on every frame are clicked,
  all four within 2.5 seconds. A button that keeps jumping is not clicked. A dialog ends the wait
  (`a_moving_target_is_clicked_where_it_stops_or_not_at_all`).
- A button in a frame of another site, out of view and with an animation, is clicked within 2.5 seconds
  (`a_click_reaches_a_frame_whose_animation_has_not_begun`).
- A waiting click by ref reaches no other row, also when the row changes during an animation, no renamed control and no
  other document. It still arrives when a loading layer leaves its row, a percentage changes and the other row goes
  (`a_waiting_click_by_ref_never_reaches_another_row_or_document`).
- With a browser that reports a new document while the target is scrolled into view, nothing is pressed
  (`an_input_never_reaches_the_next_document`).
- Twelve parts were switched off one at a time, and each time a test of this list failed: the comparison of the row, of
  the control's words and of the documents, the outermost row, leaving out the words of a layer and percentages, telling
  a row that loads from another one, comparing for refs only, the wait itself, its 250 ms for animations that do not
  begin, the 8 px and the end at a dialog. Two more made no test fail for sure: the third frame, which matters only where
  a target turns back, and leaving out animations that a page starts later, which saves up to 250 ms.
- The tests of moving and waiting clicks and of the frame passed 50 times in a row with twice as many busy loops as cores.
- `a_click_with_a_timeout_waits_for_the_covering_layer_to_leave` is part of the test of waiting clicks now. An upload whose
  page leaves before the button is pressed answers `stale_reference` now, where it said `lost_channel`.

## Limits

- Only animations and transitions of the browser that carry the target count. A target that a script moves frame by
  frame, or that something beside it pushes away, is not noticed, as before. The same holds for an animation in a frame of
  another site around the target, for one that a page starts when it is scrolled, and for one still in its delay.
- A small target in a very fast ticker is refused, though a click would often have hit it. For a button of 24 px that
  begins at 750 px a second.
- A row that changes one of its words during a real wait, as from "Saving" to "Saved" or from "12 online" to "13 online",
  is taken for another row. The input is refused, and nothing is pressed. The row can be a large part of the page when
  two of its parts are of a kind.
- A row whose old texts go without new ones, or that differs from the next only in a counter, is not noticed. Neither is
  one in a grid whose controls have no box of their own, or one around a shadow root.
- A click or a typed text makes one more call to the page, two in a frame of another site and three in a closed shadow
  root. A target that an animation carries costs about three frames.
- Desktop has its own input code and does not use this script.

NOT RUN: Desktop and attached Chrome by hand.
