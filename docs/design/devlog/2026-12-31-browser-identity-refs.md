# Browser refs that outlive a ticking clock

An agent's element ref stopped working after any change of the page, so a page with a clock could not be clicked by
ref. A ref now also holds when nothing but one clock changed. Base: `24877dd4b5`.

## Decisions

- The page script (`observe.js`) counts every change of the document, and a ref needs an unchanged count. It now leaves
  out the ticks of a clock. Every other change counts as before, also one that is undone between two reads, unless it only
  set the time wrong and back within one step of a script.
- A tick is a change of a text of at most 200 characters in which only a time such as 12:00:01 changed. All of these
  must hold as well:
  - It is the only such time in the text of the document. A log shows one in each of its entries, and there another time
    is another entry.
  - It runs. Its last tick, or the first observation of the page, is at most 2.5 seconds ago, it stays in its element, it
    goes one way, and it keeps up with the time that passes within two seconds. After a change that breaks this, two more
    ticks count.
  - A text drawn again with the same second is left out in the element of a clock that runs, and in the first 2.5 seconds
    after the first observation of the page.
  - It is not in something to click (a link, a button, a label, a field, an option, anything with a pointer cursor) or in
    a list item, a table row or an article.
- What a script sets in a field, a tick in a box for example, changes no node, and neither does a frame that loads again.
  The count never showed either, but on a page with a clock the ticks covered for them. The page script therefore counts
  apart how often the values, ticks and choices of the fields differ between two reads, also of hidden ones, and how often
  it finds a document it has not read before. The host adds this for all documents of the tab once one of them left out a
  tick, because the clock and the field can be in frames of different sites.
- The host (`ref_guard.rs`) compares what both reads delivered, as before. When the page script delivers its count, one
  time may now differ by the seconds that passed since the observation, within two seconds, but not in the clicked
  element or in anything inside it, not in one of several rows that say the same words with different times, and not in a
  closed shadow root, which the page script cannot watch. An element may then drift by four pixels, and a clock may
  change its width, because digits differ in width.
- Desktop delivers no count. There every rule stays as it was, and a clock still makes refs stale.
- This works for every kind of read, also `interactiveOnly`, which the guides recommend.
- Earlier versions left the page script alone and compared only what an observation says. Reviews failed each of them,
  because an observation leaves out much that a button acts on: the selected row of a grid, the value of a submit
  button, the text of a field, a background picture. Two versions of the page script told a clock from a live log by
  how the times change, and each still took some log for a clock. Those pages are test cases.

## Evidence

- In real Chrome a button on a page with a running clock takes a click by ref after a tick, for a full and an
  `interactiveOnly` read, also with the clock in a frame of another site. It is refused after each of twenty-one other
  changes, among them the next entries of a live log, the next event on a page that shows only the latest one, and a field
  in another document than the clock. On a page where no clock runs, a ref still outlives a new value in a field
  (`a_ref_outlives_a_ticking_clock_and_no_other_change`).
- When the page script counts every change again, as in the base commit, that test fails.
- Twenty-seven parts of the rule were broken one at a time, thirteen in the host and fourteen in the page script. The tests
  caught each one. That a clock stays in its element and goes one way has no test of its own, because other parts of the
  rule catch the same pages.

## Limits

- Any other live text makes all refs of the page stale, as before: "3 seconds ago", a clock without hours or seconds, a
  counter, a new chat message. So does a clock on a page that shows a second time with seconds, also the same one twice, in
  the title, or as part of a longer number such as a MAC address,
  a clock in a list item, a label, an element with a tab stop, a shadow root or a frame of the same site, one that passes
  the hour where its display starts again, and one that skips more than two seconds at once. A clock must also be written
  as one text into an element that stays: one that also changes an attribute or a style, that is emptied first, or that
  has its digits in texts or elements of their own counts as a change.
- A single text outside a list or an article that says the same words as before and gets a new time at least every 2.5
  seconds, or the very same text again within that time, looks like a clock. An example is a page that shows only the
  latest of a steady stream of events. For the same reason another first time within 2.5 seconds of the first observation
  of a page is taken for a tick.
- Not noticed, although the ticks of a clock covered for it before, as far as the read itself does not show it: every
  change that leaves the nodes of the page alone, except in its fields. Examples are what a script keeps in a variable or
  sets as a handler, draws on a canvas or plays in a video, style sheets that it edits or adopts, how far the page or a
  box in it is scrolled, the focus and the selected text, a popover that it opens, a box that it sets to neither ticked
  nor empty, the content of a template, and what a closed shadow root, a shadow root in a hidden element or a frame that
  the host does not read says.
- A tick reads the text of the page, about 3 ms for 1 MB, once for each step of a script that changes a time. Each read
  compares all field values, about 80 ms for 5 MB.
- Once a tick was left out, a new value in a field that was filled already makes the refs of the tab stale, and so does a
  frame that loads again. That is new: they used to hold when the clock had stopped, or did not tick between the
  observation and the click. When a field changed before the first such tick, that tick makes them stale once.

NOT RUN: Desktop and attached Chrome by hand.
