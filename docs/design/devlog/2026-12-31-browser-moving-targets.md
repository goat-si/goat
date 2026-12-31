# Browser input that waits for a moving target

A click went to the point where its target was when it was looked up. In a drawer that slides in, that point belonged to
something else by the time the mouse was pressed. Base: `0bcbb62fd1`.

## Decisions

- Before the hit test and again right before the input, the page script `settle_target.js` asks which running animations
  and transitions move the target: those of the target and what is around it, also through shadow roots and frames of
  the same site, and those elsewhere that take space. When there are none, it answers at once.
- Otherwise it waits until none of them moves the target, or until the middle of the target has stayed inside it for
  three frames and 40 ms and only endless animations are left. A button that pulses for ever is clicked.
- It waits at most three seconds, and at most half of the time that is left. A click on a target that still moves is
  refused as `field_mismatch`, and nothing is pressed. A target that moved is looked up again and hit-tested again.
- After a scroll it looks again two frames later, because a page may start an animation when it is scrolled.
- A click by ref compares what the control says, and its row when others say the same, with what they said when the
  request began. When a row is used again while the click waits for a layer to leave, the click is refused as
  `stale_reference`. A selector may name a control whose words change meanwhile, as from "Saving" to "Save".
- The document is compared once more after the last answer of the page and right before the input. The input is refused
  as `stale_reference` when it is another one. The browser module already bound a waiting click to its element and
  document between two tries.

## Evidence

- In real Chrome, a click on one of 60 narrow buttons in a sliding drawer reaches that button, a pulsing button is
  clicked, a button that keeps jumping is not, and neither is one that a layer covers after it moved
  (`a_moving_target_is_clicked_where_it_stops_or_not_at_all`).
- A waiting click by ref reaches no other row, no renamed control and no other document
  (`a_waiting_click_by_ref_never_reaches_another_row_or_document`).
- With a browser that reports a new document during the last check, nothing is pressed
  (`an_input_never_reaches_the_next_document`).
- Twelve parts of the change were switched off one at a time. The tests caught ten. Without the comparison of the
  control's own words, another part catches the same page. Without the rule for endless animations a pulsing button is
  still clicked, but only after three seconds.
- `a_click_with_a_timeout_waits_for_the_covering_layer_to_leave` is part of the test of waiting clicks now.

## Limits

- Only animations and transitions of the browser count. A target that a script moves frame by frame is not noticed,
  as before.
- An animation in a frame of another site around the target is not seen.
- A click makes two more calls to the page.
- Desktop has its own input code and does not use this script.

NOT RUN: Desktop and attached Chrome by hand.
