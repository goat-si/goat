# Browser input that waits for a moving target

A click went to the point where its target was when it was looked up. In a drawer that slides in, that point belonged to
something else by the time the mouse was pressed. Base: `926123a41d`.

## Decisions

- Before it scrolls to the target, a click, or the click that focuses a field, asks the page script `settle_target.js`
  whether a running animation or transition of the browser carries the target: one of the target itself or of what is
  around it, also through shadow roots and frames of the same origin. When there is none, the script answers at once.
- Otherwise the script works out where the target will be. It sets those animations ahead in steps of 10 ms, reads the
  box, and sets them back before anything is drawn. When the middle of the target stays within 40% of its size, or
  within 8 px, the input goes out at once, as it did before. Nothing is watched over several frames, because that
  would move the press into another moment.
- It looks 100 ms ahead while an animation runs that was there at first and ended within three seconds from then.
  Otherwise waiting does not help much, and it looks 20 ms ahead, so that a pulsing button, a slow zoom and most tickers
  are clicked. One that was there at first and ends within that look is waited for, because its target may jump back then.
  Animations that a page starts later, or starts again, are looked at 20 ms ahead.
- While waiting helps, a target whose middle is beside the window is waited for too, unless it is in something that
  scrolls sideways.
- After a wait the target has to stay for 100 ms before the click goes out, unless nothing that ends moved it. A page often starts the next move a frame or
  two after the last one.
- When the target would leave its place, the script looks again on every frame until it stays. A click with `timeoutMs`
  waits until that is used up, others about three seconds at most and at most half of the time that is left. Then the
  input is refused as `field_mismatch`, or as `expired` when the request itself has a second left, and nothing is pressed.
  After an earlier try that scrolled, the outcome of such a refusal is unknown.
- An animation that has not begun 250 ms after the script first saw it is left out. A frame of another site that is out of view begins none.
- From the scroll on, an input does what it did before. Nothing is added between the scroll and the press, because pages
  react to a scroll. A drag scrolls to its two ends one after the other, so neither end is waited for. A hover is not
  either.
- An input by ref that waited is refused as `stale_reference` when words, labels, field values or the addresses of links
  and pictures went and others came
  meanwhile, anywhere on the page, its open shadow roots and its frames of the same origin. This goes for uploads and for
  typed text too. The check of refs before every input (`ref_guard.rs`) already refuses one when the page changed since
  the agent read it, so this keeps up what held when the wait began.
- For an input by role selector that waited, the selector is looked up once more. When it finds another control or none,
  the input is refused as `stale_reference`. So the name counts by the rules that found it, and the rest of the page does
  not. A CSS selector names no words, and nothing is compared for it.
- The script reads what each element says itself when the wait begins and again at its end. An element that stayed and
  says something else counts. Those that came or went are compared by the innermost box around them that stayed, and
  count when words went there and others came. So a list whose rows are filled again with one more at the top counts,
  and one that only got longer or shorter does not. Scripts, styles and the title never do. One
  clock like "12:04:31" outside the control may go on by what passed and 1.5 seconds, unless another element says the
  same words with a time, as the entries of a log do. A control that
  got another parent is refused too.
- A left click that waited is refused as `stale_reference` when the page turned on or off, opened or closed meanwhile what
  the click toggles, because it would turn that back: a checkbox, also through its label, a summary, or a button or
  switch with `aria-checked`, `aria-pressed` or `aria-expanded`. Typing toggles nothing, and neither does a radio button. A
  checked click answers that the state is there already, when nothing else changed.
- A click that waits for a layer to leave compares nothing, as before. It stays bound to its element and document.
- The documents of the page and of the frame are compared when the target has its point. When one is another, the input
  is refused as `stale_reference`, or its outcome is unknown when something was sent before. When a page leaves during the
  wait, its element is gone, and the input is refused as `field_mismatch` or its outcome is unknown.
- A dialog that opens during the wait ends the input as `dialog_open`, and nothing is pressed.
- The second click of a checked click can wait too. When it is refused, the state is read once more. When the
  page went on to another document or shows a dialog, the answer says nothing about it.

## What earlier versions got wrong

- `aa4efd4e6e` waited for every finite animation to end, so a banner with a slow zoom took six seconds and the button of a
  toast was gone.
- `e8a5a3d13f` looked again two frames after the scroll. In that time a bar slid over a link, and a list drew other rows
  into the same elements.
- `563e660aa8` waited without end for animations that never begin, and still waited between the two scrolls of a drag.
- `5ca491d23b` took the slow start of an animation for a slow target and pressed its neighbour. `0548ba893f` did the same
  above 500 ms. Both measured three frames, and that delay moved the press into the fast part.
- The first four tried to tell the row of a control from its surroundings and to compare that. Reviews found rows that
  were filled again unnoticed, and rows that only loaded and were refused. `0548ba893f` compared the page, but left out
  shadow roots beside the target and role selectors.
- `fa73610fc3` sent the click in the last milliseconds of an animation, right before its target jumped back. It took a
  script or a pixel that came and went for changed words, and compared nothing for uploads.
- `d9e777b3fd` refused a target that starts a new animation on every frame, because one of them always ended. It left out
  an animation that began later than 250 ms into the wait, such as a second phase, and pressed the next row.
- `cfcd946c85` sent the click in the frame in which the first move of a target ended, right before the page started the
  next one. It dropped the word check when the page froze for longer than the wait, and took "10:05" for a tick of "10:00".
- `689e5dea8f` climbed from each field through `parentNode` and never came back when a form has a field of that name. It
  lost the state of a checked click about every second time when the second click was refused. Its word check kept a list
  of changes, which missed some and took others for new. Comparing two readings replaced that.
- `446bf947bf` set a transition ahead past its end. Chrome takes it for over then, and when the page started its next
  one at once, that one never ran. It stops 1 ms before the end now. It also compared the whole page for role selectors.
- `87467b9e43` left out the 100 ms of calm when the target also had an endless animation, such as a pulse. It compared
  all words of the page in one row, so a list that moved down by one looked the same. It took "10:01" for a tick of
  "10:00" and left out a closed shadow root around the target.
- `2c351f8f8a` took the entries of a log, each a second apart, for clocks that tick. It let a longer text pass as one that
  is still being written, and compared no addresses of pictures.
- `60cc67cd9a` turned a box off that the page had turned on during the wait. It did not read the title of a drawing or the
  text in a slot, which can be all the name that a control has.
- `08d3e68ce6` looked at the state of the target alone, so a click on the knob inside a label turned the switch off again.
  It compared pictures only when they stayed, and could confirm a box of another row. For a role selector it compared
  each element, so the same name in other elements was refused.
- `f9a306dd8e` took the options of a list and the label of a control for its name, and refused text for a field whose list
  opened, or a button in a box that opened. It asks the role selector again now, and looks at what a click toggles only.

Each of these came from a review that ran pages on the base and on the change.

## Evidence

- In real Chrome, a click on one of 60 narrow buttons in a sliding drawer reaches that button, and so does one on a 24 px
  button in a row that is pushed aside for 600 ms with a slow start. A button in a toast, one that pulses, a link without
  a height in a slow drift, one in a box that a script moves on every frame and one that starts an animation on every
  frame are clicked, all five within 2.5 seconds. The row that is pushed aside moves once more a frame
  after it arrived. A button
  that keeps jumping is not clicked. A dialog ends the wait
  (`a_moving_target_is_clicked_where_it_stops_or_not_at_all`).
- A button in a frame of another site, out of view and with an animation, is clicked within 2.5 seconds
  (`a_click_reaches_a_frame_whose_animation_has_not_begun`).
- A waiting click arrives when a layer leaves and its target then slides in. One by ref or by role is refused when a row
  gets another name during the slide, one by ref also when the name is in a shadow root, and it arrives when text is only
  added (`a_waiting_click_reaches_its_target_and_by_ref_no_other_content_or_document`).
- With a browser that reports a new document while the target is scrolled into view, nothing is pressed
  (`an_input_never_reaches_the_next_document`). That test runs a drag. Clicks use the same code.
- An upload by ref whose page says something else after the wait is refused and attaches nothing
  (`uploads_without_file_access_go_in_parts`).
- On a page whose strip of 32 px buttons slides 400 px a second and starts again every 1.2 seconds, 40 of 40 clicks at
  different moments reached their button. That was a run by hand and is no test.
- Twenty-two parts were switched off one at a time, and each time a test of this list failed: the wait, the 250 ms, the
  100 ms of calm, also beside an endless animation, leaving out animations that start later, stopping before the end of a transition, the 8 px,
  the comparison after the wait, the one of elements that stayed, the rule for clocks, asking a role selector again, the state of the control, also through its label, pictures that are drawn again, the answer of a checked click for it, leaving out CSS selectors, text that only came, shadow roots
  beside the target, role selectors, uploads, the end at a dialog and the comparison of the documents. No test tells the
  100 ms from the 20 ms, because that depends on when the mouse is pressed.
- The tests of moving and waiting clicks and of the frame passed 50 times in a row with twice as many busy loops as cores.
- `a_click_with_a_timeout_waits_for_the_covering_layer_to_leave` is part of the test of waiting clicks now.

## Limits

- Only animations and transitions of the browser that carry the target count. A target that a script moves frame by
  frame, or that something beside it pushes away, is not noticed, as before. The same holds for an animation in a frame of
  another site around the target, and for one that a page starts when it is scrolled.
- A click with `timeoutMs` under a layer goes to the element it began with, also when a page writes another row into that
  element before the layer leaves. That is as before.
- A CSS selector goes to the element it found, also when the page writes other words into it during the wait.
- An input by ref that waited is refused when any text of the page was replaced meanwhile, even one far away, such
  as "Loading" by a price. Nothing is pressed, and the agent can read the page again.
- A small target in a very fast ticker is refused, though a click may have hit it. For a button of 24 px that begins at
  about 480 px a second. A target that is both covered and fast is refused as `field_mismatch` after the wait, where it was
  `occluded` at once.
- A toast that is already on its way out is waited for, and its button is gone then.
- Setting an animation ahead and back sends no event for it. When it changes a layout size or a font size, transitions of
  elements inside may start and report `transitionrun`.
- A selector names the element it found first. When the page draws that again during the wait, the input is refused
  as `field_mismatch`, with `timeoutMs` after that time.
- Text that grows is taken for other text.
- A target carried by an animation that runs longer than three seconds, such as a toast that slides in, stays and slides
  out in one, is only looked at 20 ms ahead. That is about as before.
- A click can come later than before though it would have hit then, when its target moves on within the next 100 ms. It
  waits for the end of the animation, three seconds at most.
- No test moves a field while text is typed by ref. That path hands on the same comparison as a click.
- When a page swaps whole label boxes between rows whose controls stay, or labels that are beside each other in one box,
  an input by ref does not notice. Texts right inside a closed shadow root within another one are not read.
- An animation in a closed shadow root around a slot, or of a part that only a pseudo-element names, is not seen.
- On a page with tens of thousands of elements inside the box that is animated in size, one look takes up to a second.
- A target that a script moves again and again with less than 100 ms between is refused when each move ends.
- For a target in a frame of another site only the words of that frame count.
- A role selector does not notice that the row around its control says something else, and neither did it before.
- A click or a typed text makes one more call to the page, two in a frame of another site and three in a closed shadow
  root.
- Desktop has its own input code and does not use this script.

NOT RUN: Desktop and attached Chrome by hand.
