# Browser input that waits for a moving target

A click went to the point where its target was when it was looked up. In a drawer that slides in, that point belonged to
something else by the time the mouse was pressed. Base: `0bcbb62fd1`.

## Decisions

- Before the hit test and again after the scroll, the page script `settle_target.js` asks whether a running animation or
  transition may move the target: one of the target or what is around it, also through shadow roots and frames of the
  same site, or one elsewhere that takes space. When there is none, it answers at once.
- Otherwise it measures. The target stands still enough when a click at its middle would have hit it for three frames
  and 40 ms. Which animation runs, and for how long, does not matter: a button that pulses, one in a slow zoom and one in
  a toast that leaves later are clicked after that look.
- One landing waits at most three seconds, at most half of the time that is left, and for a click at most its own
  `timeoutMs`. When that is used up, 150 ms are left for a look. A click or a typed text whose target still moves is
  refused as `field_mismatch`, and nothing is pressed. A hover or a drag then goes on, as before.
- After a scroll it waits two frames, because a page may start something when it is scrolled, and reads the point again.
- A click by ref that had to wait compares what the control says, and the texts of its row, with what they were before.
  It is refused as `stale_reference` when the control says something else, or when texts of the row went and others came.
  Texts that only came or only went are a row that loads. Counters such as "5s ago", "in 0:30" or a last "(5)", and the
  words of a layer over the control, do not count. A click that did not wait compares nothing.
- The document is compared once more at the end of the landing. The input is refused as `stale_reference` when it is
  another one. The browser module already bound a waiting click to its element and document between two tries.
- A dialog that opens during the wait ends the input as `dialog_open`, and nothing is pressed.
- Refusals of a landing say what happened, also after its scroll: nothing but a scroll was sent.

## What the first version got wrong

Two reviews of `aa4efd4e6e` failed it. It waited for every finite animation to end, so a banner with a slow zoom took six
seconds and the button of a toast was gone. It compared the row only before the wait, so a list that was filled again
during the wait lost the wrong entry. It took a row for changed when a loading layer left it or another row came. It
used the old point when a page moved the target in the two frames after the scroll. Each of these is a case in the
tests now.

## Evidence

- In real Chrome, a click on one of 60 narrow buttons in a sliding drawer reaches that button. Buttons in a toast, in a
  pulse, in a zoom of 20 seconds and one that the page moves after the scroll are clicked, all four within 2.5 seconds. A
  button that keeps jumping is not clicked, and neither is one that a layer covers after it moved. A dialog ends the wait
  (`a_moving_target_is_clicked_where_it_stops_or_not_at_all`).
- A waiting click by ref reaches no other row, also when the row changes during an animation, no renamed control and no
  other document. It still arrives when a loading layer leaves its row or the other row goes
  (`a_waiting_click_by_ref_never_reaches_another_row_or_document`).
- With a browser that reports a new document during the last check, nothing is pressed
  (`an_input_never_reaches_the_next_document`).
- `a_click_with_a_timeout_waits_for_the_covering_layer_to_leave` is part of the test of waiting clicks now.
- Nine parts were switched off one at a time, and each time a test of this list failed: the comparison of the row, of
  the control's words and of the document, leaving out the words of a layer, telling a row that loads from another one,
  the two frames after a scroll, reading the point again, the wait itself and the end at a dialog.

## Limits

- Only animations and transitions of the browser count. A target that a script moves frame by frame is not noticed,
  as before.
- An animation in a frame of another site around the target is not seen.
- A row that changes one of its words while a click by ref waits, as from "Saving" to "Saved", is taken for another
  row. The click is refused, and nothing is pressed.
- A row whose old texts go without new ones, or that differs from the next only in a counter, is not noticed. The same
  holds for a single control outside a dialog, an article, a list item or a table row, and for a row around a shadow root.
- After the landing a click still asks the page for its witness, and a typed text for the kind of its field. A document
  that changes in that moment is not noticed, as before.
- A click makes two more calls to the page. After a scroll it takes two frames and two further calls. A page with an
  animation that may move the target costs about 40 ms for each of the two looks.
- A hover does not pass on its `timeoutMs`, so on a target that never stops it can take three seconds.
- Desktop has its own input code and does not use this script.

NOT RUN: Desktop and attached Chrome by hand.
