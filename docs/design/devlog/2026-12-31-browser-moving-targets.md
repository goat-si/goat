# Browser input that waits for a moving target

A click went to the point where its target was when it was looked up. In a drawer that slides in, that point belonged to
something else by the time the mouse was pressed. Base: `24641117d7`.

## Decisions

- Before it scrolls to the target, a click, or the click that focuses a field, asks the page script `settle_target.js`
  whether a running animation or transition of the browser carries the target: one of the target itself or of what is
  around it, also through shadow roots and frames of the same site. When there is none, the script answers at once.
- Those that are there at that moment and end within 500 ms are waited for. A short one may start slowly, so what it does
  now says little about where the target is when the mouse is pressed.
- One that has not begun shows its first position, so it is given 250 ms to begin. A frame of another site that is out
  of view begins none.
- For the others the script measures three frames. The target is slow enough when a click at its middle would still hit
  it one frame (16 ms) later, or when it moves less than 8 px in that time. A button that pulses, a link in a slow drift
  and a button in a toast that leaves later are clicked after that look. A target that is too fast is waited for.
- One try waits about three seconds at most, and at most half of the time that is left. A click with `timeoutMs` tries
  again until that is used up, also after a try that scrolled. Then the click is refused as `field_mismatch`, and nothing
  is pressed.
- From the scroll on, an input does what it did before. Nothing is added between the scroll and the press, because pages
  react to a scroll: a bar slides in, or a list draws other rows into the same elements. A drag scrolls to its two ends
  one after the other, so neither end is waited for. A hover is not either.
- An input by ref that waited for a moving target is refused as `stale_reference` when words, labels, pictures or field
  values anywhere on the page gave way to others meanwhile. What only came does not count, and neither does a clock like
  "12:04:31". The check of refs before every input already refuses one when the page changed since the agent read it
  (`ref_guard.rs`), so this keeps up during the wait what held when it began. A selector compares nothing.
- A click that waits for a layer to leave compares nothing, as before. It stays bound to its element and document.
- The documents of the page and of the frame are compared when the target has its point. When one is another, the input
  is refused as `stale_reference`, or its outcome is unknown when something was sent before.
- A dialog that opens during the wait ends the input as `dialog_open`, and nothing is pressed.
- The second click of a checked click can wait too. When the page goes on meanwhile, the answer says nothing about the
  state any more.

## What earlier versions got wrong

- `aa4efd4e6e` waited for every finite animation to end, so a banner with a slow zoom took six seconds and the button of a
  toast was gone.
- `e8a5a3d13f` looked again two frames after the scroll. In that time a bar slid over a link, and a list drew other rows
  into the same elements.
- `563e660aa8` waited without end for animations that never begin, and still waited between the two scrolls of a drag.
- `5ca491d23b` took the slow start of a short animation for a slow target and pressed its neighbour.
- All four tried to tell the row of a control from its surroundings and to compare that. Each time a review found rows
  that were filled again unnoticed, and rows that only loaded and were refused. That comparison is gone.

Each of these came from a review that ran pages on the base and on the change.

## Evidence

- In real Chrome, a click on one of 60 narrow buttons in a sliding drawer reaches that button, and so does one on a
  button in a row that is pushed aside with a slow start. A button in a toast, one that pulses, a link without a height in
  a slow drift and one in a box that a script moves on every frame are clicked, all four within 2.5 seconds. A button that
  keeps jumping is not clicked. A dialog ends the wait
  (`a_moving_target_is_clicked_where_it_stops_or_not_at_all`).
- A button in a frame of another site, out of view and with an animation, is clicked within 2.5 seconds
  (`a_click_reaches_a_frame_whose_animation_has_not_begun`).
- A waiting click arrives when a layer leaves, also when its target then slides in for longer than one try waits. One by
  ref is refused when a row gets another name during the slide, and arrives when text is only added
  (`a_waiting_click_reaches_its_target_and_by_ref_no_other_content_or_document`).
- With a browser that reports a new document while the target is scrolled into view, nothing is pressed
  (`an_input_never_reaches_the_next_document`).
- Eleven parts were switched off one at a time, and each time a test of this list failed: the wait, waiting for short
  animations, the 250 ms, the 8 px, the comparison after the wait, leaving out selectors and text that only came, the end
  at a dialog, the comparison of the documents, and for a try that scrolled both the next try and its plain answer. The
  third frame, which matters only where a target turns back, made no test fail for sure.
- The tests of moving and waiting clicks and of the frame passed 50 times in a row with twice as many busy loops as cores.
- `a_click_with_a_timeout_waits_for_the_covering_layer_to_leave` is part of the test of waiting clicks now.

## Limits

- Only animations and transitions of the browser that carry the target count. A target that a script moves frame by
  frame, or that something beside it pushes away, is not noticed, as before. The same holds for an animation in a frame of
  another site around the target, for one that a page starts when it is scrolled, and for one that starts slowly and
  takes longer than 500 ms.
- A click with `timeoutMs` under a layer goes to the element it began with, also when a page writes another row into that
  element before the layer leaves. That is as before.
- An input by ref that waited is refused when any text of the page was replaced meanwhile, even one far away, such as
  "Loading" by a price. Nothing is pressed, and the agent can read the page again.
- A small target in a very fast ticker is refused, though a click would often have hit it. For a button of 24 px that
  begins at 750 px a second. A target that is both covered and fast is refused as `field_mismatch` after the wait, where it
  was `occluded` at once.
- A toast that is about to leave within 500 ms is waited for, and its button is gone then.
- A click or a typed text makes one more call to the page, two in a frame of another site and three in a closed shadow
  root. A target that an animation carries costs about three frames.
- Desktop has its own input code and does not use this script.

NOT RUN: Desktop and attached Chrome by hand.
