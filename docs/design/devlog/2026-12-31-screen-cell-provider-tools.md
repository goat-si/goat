# Screen cells across the providers

## Goal
Every provider calls `goat_screen_run` the same way. Codex sees it without a tool search, Claude never turns one approval
into a standing one, Antigravity gets answers it can hold, and a refused call never shows another cell's title.

## Baseline & Audit Evidence
Base `a7112752fe9189a2df6cad463341b9074388491a`, observed on 2026-12-31.

- `crates/goat2-host-ports/src/mcp/outbound.rs:69` let `screen.run` answer with up to 256 KiB, because it is registered
  as a write. Only `code.run` was held to the caller's limit, so an Antigravity screen cell could pass 8 KiB.
- `long_output.rs` kept 16 KiB of each text for every provider, twice what an Antigravity answer may hold.
- A failed screen call without a cell id took the title and actions of the oldest finished cell. The extended test in
  `cell_recover.rs` showed "Queued title" before the fix.
- Claude offered "Accept for session" for the screen tool, and `requests.rs` answered it with a session rule. The extended
  test in `tool_redaction_tests.rs` failed before the fix.
- The host sends Pi its own instructions. The text inside the Pi extension is used only when those are blank, and its
  screen sections did not name phones or the current refusal rules.

## Decisions
- `screen.run` follows `code.run` for all providers: 8 KiB for Antigravity and 32 KiB for the others (coordinator,
  2026-12-31). The whole answer is saved to a file for a local thread with full access.
- A cut answer keeps in `value` the cell's id, status, safety, calls that may have landed, error and title. Without them an
  agent could repeat an action that already happened, and the timeline could give the row another cell's title.
- An answer over the limit is not the base of the next desktop diff, because the agent did not read all of it.
- One text of a screen answer shows at most half of the caller's limit. That leaves 16 KiB as before, and 4 KiB for
  Antigravity.
- The Pi prompts moved to `pi-goat-mcp-prompts.ts`. GOAT writes it beside the extension, before the extension itself.

Locators (second pull request):

- The cell cannot count the matches of a plain CSS selector: a script in the page makes GOAT refuse a later secret fill there,
  so a CSS click that opens a login form would block the login. A review of the first version found this. The hosts count
  instead (fourth pull request).
- A CSS locator acts first and waits only after the host found no element and sent nothing. A hit costs no extra call. The
  host does not wait for selectors such as `[href*="/cart"]`, so there the action itself asks again.
- The names in a refusal are whole or left out, because the host cannot recognise half a secret. A field
  gives its label, never what it holds.
- The page script is a file of its own. The pattern matcher is left out unless a step has a pattern, because the host
  checks every byte of an expression.
- Held keys, held mouse buttons and paste need host changes and follow separately.

Request wait (third pull request):

- `tab.waitForResponse` needs only the cell, because each recorded request already has a rising number. It asks for the cursor. A
  default would have to guess whether a request that ended just before the wait belongs to the action.
- It takes the first request with a status or a failure. One that started earlier and gets no answer would block it otherwise.
- It leaves out CORS preflights. A review found that a preflight answered with 204 hid the real request, which had failed: the
  request had the lower number, so the next wait skipped it.
- The numbers start again when a tab slept or was claimed again. A wait that ends without a match checks for
  that. It does not notice a restart once the new numbers have passed the cursor.
- On a page with more than 200 requests between two looks, the one that was waited for can be gone. The wait then ends as a timeout.

Several CSS matches (fourth pull request):

- `query_selector.js` understands `>> nth=N` at the end of a selector. Both hosts share it. An action looks for the match after
  the first one and refuses when there is one. The wire format stays as it is.
- The refusal has no count and no names. The wire carries only a reason, and reading the names needs a script in the page.
- The sign-in of GOAT looks for the password field with a general selector. It now asks for the first match by name, because a
  page with two password fields would refuse it otherwise.
- The end of a drag is looked up twice: once before the start is scrolled, only to refuse several matches, and again after. A
  review found that keeping the element of the first lookup dropped on the wrong row of a list that reuses its elements.
- After an action has been sent, a lookup that finds several matches is never answered as "nothing was sent".

Pause after writes (fifth pull request):

- `GOAT2_BROWSER_PACE_MS` on the host sets a pause of up to 5 seconds after each write on a tab. It is off by default.
- The host holds the answer to the write back. The first version paused before a write. A review found that the element had been
  looked up by then, so a click could land on what the page had put in its place meanwhile.
- Opening a tab, navigation, clicks, keys, text, fields, lists, drags and uploads pause. The keys for copy, cut and paste do not, because a
  copy of the person could pass for one of the agent for longer. Secret fills do not, because they hold the permit of the vault.
  `evaluate` and answers to dialogs do not either.
- An action of two calls never pauses in the middle. The cell marks its first call. `tab.press("Enter", "#field")` pauses after
  the key. A fill with a target does not pause at all.
- A pause leaves half a second of the cell's time for the answer. A write that pauses is refused as `not_sent` in that time,
  because the next one would follow without a pause. An action of two calls is refused in the last one and a half seconds. If its
  click takes longer than that leaves, the key can still be refused after the click, and the answer is `unknown_outcome`.
- While a pause lasts, the cell keeps its turn in the browser. The pause is a courtesy to sites. An agent can avoid it.
- With the pause on, text locators in one `Promise.all` still look up all their elements before the first write. A wait for a
  download that starts beside its click begins after the pause, so an attached Chrome can miss a small file.
- An emergency stop during a pause reports the finished write as interrupted. After `screen.openTab` the site note is then not shown.
- A shorter pause for loops over many pages follows with the helper for such loops. Nothing would use it yet.

Replace and paste (sixth pull request):

- `tab.type(text, target, { replace: true })` and `tab.paste(text, target?, { html })` reach the host's verified replace and
  paste. Locators have both. A replace on a tab names its field, and the cell refuses one without before it sends anything.
- When the field ends up with other text than given, the result says `matches: false` with a short note.
- `tab.paste` pauses like typing. It brings its own text, so the reason for leaving out the paste key does not apply.
- A review found that a locator with `.first()` called itself without end when it pasted, and before that when it selected. Locators
  now use the tab's own methods. A low-level call that names its field `target` is refused, because the host would drop the name.
- A temporary test, not kept, ran both against Chrome in plain fields, a field that cuts its text and an editor.
- After an unknown outcome on a tab the rest of the cell does not run, also after an observation, although the message says
  so. This is as before.
- On Windows, a start as a scheduled task is refused when `GOAT2_BROWSER_PACE_MS` differs from the setting of the account.

Key for a field (seventh pull request):

- `tab.press(key, target)` is one call. It used to click and then send the key wherever the focus was. The engines now check that
  the focus landed on the target and answer `focus_mismatch` when it did not.
- The engines compare the page before and after an input to say whether it did something. For a key with a target they now look
  after the click. Before, the click would have counted: a key that did nothing in an empty field was answered as confirmed, and
  so was one on a checkbox that the click had toggled. Both tests fail with the old order.
- A desktop without `browser_field_writes` never gets a key with a target.
- Late effects of the click get 50 ms to show before that look, as they had when the click was a call of its own. What shows later
  can still count for the key.
- The direct engine looks for a dialog and a moved focus once more right before the key. A review found that a dialog in that
  moment swallowed the key, and the answer was confirmed. Desktop checks the focus of the target there, which also finds a dialog.
- A point has no element whose focus could be checked. After a click on a point the direct engine looks for another page instead.
  Desktop does not, so there the key can reach the page that the click opened.
- A key for a password field in a frame of another site is refused and nothing is sent, because typing there is. The two calls
  allowed it. A key without a target still works after the fill.
- A canvas or the page itself cannot hold the focus, so a key for it is refused after the click. It needs a click and a key without
  a target.
- The low-level `press_key` and the steps of `tab.batch` used to ignore a target. They now click it.
- Copy, cut and paste keys with a target are refused before anything is sent, as on Desktop. The clipboard is checked right before
  the call. With the click inside the call, the person could copy something in between, and the key would paste it.
- Only the secret fills are still two calls.

Reading rows (eighth pull request):

- `tab.extract` reads repeated parts of a page as plain objects. It is one read-only script in the page, sent as an evaluate call, so
  the masking, blocked sites and cookie rules of that call apply.
- A page can put a secret into several cells, and a rule that needs the word before a token does not match the token alone. The script
  sends the whole text of each row too. The host masks it, and the cell drops every text that is no longer in it. The agent gets `null`
  and a count.
- Hidden text and text in editors is dropped the same way. A first version dropped the whole row when one cell could be edited.
- Desktop refuses an answer over 64,000 bytes and cuts a text over 4096 characters. The script counts bytes and stops at a whole row,
  because a page in Korean reaches the limit with a third of the letters. The text of a long row goes out in pieces that overlap, and a
  value must still be in every piece that had it. In a single piece a token can stand without the word that shows what it is.
- A review found that one long comment failed the whole call on Desktop, and that Desktop had masked the names in the answer after a row
  such as `password=`. The answer is now a list without names.
- Desktop masks neighbouring texts together. A harmless row beside `password=` is withheld too.
- Two more reviews found leaks that all came from changing a text before the host masked it. Without its line breaks, a Cookie header or a
  private key is not recognised. With other spaces or accents, or cut, a secret that the host knows from a field or a cookie is not found.
  The host now gets the text as the page has it, and once more without breaks for a token after the word Bearer. The cell cleans up
  after the masking. A text over 2000 characters is left out, because it could be part of a secret that no piece has whole.
- A random test in Chrome put secrets at random places and compared the answer with a masked evaluate of the same elements. It found none
  in 12,000 rows, and 182 in 1,000 rows of the version before. Its first form had no secrets the host knows from fields and cookies, and
  passed that version.
- Known limit: when a page splits a secret of more than about 2,800 characters over several elements, a field that selects one of them can
  show its part. A masked evaluate of the whole row hides it, one of that element shows it too.
- Links and labels are masked alone, as in any evaluate call. Frames and shadow roots are not read.

Text of a locator (ninth pull request):

- `text()` of a locator and the names in a `target_ambiguous` answer had the same fault as the first versions of extract. The page script
  cleaned the text up before the host masked it. A Cookie header in the middle of a text and a known secret with two spaces were shown.
- The script now sends the text as the page has it and once more on one line. The cell goes through both in order. What is hidden in
  either stays hidden, and the words on the same line can go with it.
- A first version sent every text twice. The host refuses a reply over 64 KB, so long pages could not be read any more. A text that
  does not fit twice is now sent once, as the page has it. A token on the line after the word Bearer then shows, as in an evaluate call.
  A text that does not fit even once goes without its indentation. Known limit: a known secret with indented or blank lines inside is not found
  in such a text.
- A name put together from several elements keeps a line break between them, or a Cookie header in the second one would show.
- Desktop reads an answer together with the one before it. After a text that ended in `token=` it masked the names in the next answer, and
  the locator found nothing. Each text now ends with a line break. An answer that is masked all the same is an error.
- The random test found 189 texts in 1,000 pages before that a masked evaluate of the same element hides, and none in 12,000 after.

Crawling a site (twelfth pull request):

- `tab.crawl` opens pages with `goto` and not with `tab.fetch`: many pages draw their links with scripts. Each page costs four of the 64
  calls of a cell (open, links, status, text), so a cell reads about twelve.
- The rules for blocked hosts, sign-in pages, CAPTCHAs and a person's control are the host's own. Every page script and every navigation goes
  through them, and the crawl ends at the first such refusal.
- The HTTP status comes from the list of requests. The page's own performance entries are closed to scripts, because they name addresses.
- Loading an address can change something on a badly made site. Links whose path, parameters or whole text are an action are left out.
  Words inside a longer text do not count, or a page about deleting a branch would be missed.
- A redirect to a dead address ends the input of the cell. That page is skipped, or the next call would meet it again.
- Only an error about the page itself leaves it out. After any other error the page stays, at the end of the queue, so that one sign-in page
  does not keep a continued crawl from the other pages.
- The page script can be lied to by the page, so its address decides nothing. The host's own address of the text or rows does, read with them.
- A page that never answers used up the cell, and the pages read before it were lost. Calls of a crawl now carry `limitMs`, which the host
  takes as an earlier end: at most 15 s, and 3 s before the cell ends. A timer in the cell is no way out, because a call that is still
  open makes the cell fail.
- A result stays below 60,000 bytes of the 64 KB that a cell returns. A continued crawl returns only its new pages and the addresses of
  the earlier ones. A page that does not fit any more is left for the next call.

Picture of one element (thirteenth pull request):

- `tab.screenshot({ target })` and `locator.screenshot()` are a crop. The locator script says where the element lies, after it scrolled it into view
  when needed. So all browsers can do it, and the whole window is masked before it is cut. The `target` field of the screenshot request stays
  unused, since no host reads it.
- An element number is refused. Its place is the one of the last observation, and after a scroll the picture would show something else.
- The box of an element says nothing about what shows there. In a list that scrolls, the box of a hidden row lies over whatever comes after the
  list. So the script cuts the box with every container that cuts its content, and scrolls when a part is missing.
- In a page without a doctype the html element is as high as the page. The size of the window comes from `visualViewport`, which also holds
  in a page that is zoomed with two fingers.
- The locator script had grown to 332 characters under what Desktop takes. It is now sent without comments and indentation, and the
  part for a picture (`element_box.js`) goes along only when it is needed.

Holding a key or a button (fourteenth pull request):

- `holdMs` of a tab's `press` and `click` is a hold inside one call, as apps and phones have it. Desktop ends each call with the release of everything
  the call pressed, and the check for clipboard keys looks at one call. A key that stays down between calls would weaken both. So the page cannot
  be observed during a hold.
- On the direct path a call that was cancelled left the key down in the page, in theory also without a hold. What an input pressed is now noted
  before it goes out, and is let go outside the call when the call could not do it.
- A person who takes the tab waits for the running call, for three seconds at most. A hold ends as soon as they ask.
- A dialog that opens during a hold ends it, and the release reaches the page after the dialog. The review found that both hosts dropped
  a release that met an open dialog and counted it as sent, also for a click without a hold. Desktop now keeps it until the dialog closes.
  On the direct path the release waits for that before its own two seconds start, because the extension gives up behind a dialog.
- Stop and a takeover end a hold on Desktop at once. Closing the tab ends one on the direct path as well.
- An older desktop ignores the new field and would only tap, so the host refuses a hold there (`browser_holds`).
- In a person's own Chrome the extension refused the host's release once the person had the tab, and detached. It now notes what it pressed
  and lets go of it before it detaches, and waits half a second for the page at most (fifteenth pull request). A drag
  that is on is cancelled: without that, Chrome gave the page none of the person's own mouse input after a takeover. A new page or a
  finished drop clears the notes. The release is still lost when Chrome detaches first (its own Cancel, the page's DevTools), when the extension
  restarts during a hold, and when a dialog is open at the takeover, because Chrome holds input back behind one.

Collecting rows (tenth pull request):

- `tab.collect` repeats the read of extract while it scrolls. The page script says how far the last row lies below the edge, and the scroll
  goes that far and half a screen. The last row read stays in sight, so a list that reuses its elements skips none.
- The script answers with a print of the text and links of all rows it has read. When it no longer fits, the list changed and is read from
  its start. A first version looked at the last known row only, and lost rows of lists that reuse a fixed set of elements.
- Whether a list ended is told by the scroll position. The first version took the place of the last row for it and stopped too early.
- Only rows that follow each other count for the scroll. A table that shows a part of its rows has an empty one as high as the rest, and
  can have one with a total below it.
- Many lists draw rows before their data comes. Two versions scrolled past them and called it the end: one waited for nothing, one only for
  rows without any content, and a checkbox or a row number was content enough. Loading is now told by the fields that were asked for, and
  by other elements in the place of rows. `incomplete` says when the data did not come in time.
  Two versions looked for placeholders by their order in the document, and lost rows with a wrapper each and lists that reuse their
  elements. What counts now is all that shows below the last row in view and is no row, also inside the wrapper of a row. Left out are a
  heading element right above rows, what most other rows have as well, and what reaches less than half a row, all of it together. Words
  alone say nothing, because a placeholder can say "Loading": what is the same for all rows counts unless it is a link or button. One
  row with a line below is `incomplete` without need: too much is said there and not too little. Empty places between the rows and above
  the first one matter too, because rows can load in any order. Waiting for each of them made feeds with room for advertisements stop
  early. One that reaches below the last row in view is always waited for. One further up only matters when the list takes rows out of the
  page again, so it is waited for, and not scrolled past, at the first read and in lists that did that. That shows by the places of the
  first rows, because their texts can change. A kind of place that stayed empty for one whole wait is not waited for again, and the result
  is `incomplete`. In others they only make the result `incomplete` when they are left at the end. Still lost without a word: placeholders
  with words or a picture between loaded rows, a loader outside the element that holds the rows, and a loader of less than half a row.
- An element in `in` that is taller than the view and has no room to scroll, or that does not hold the rows, is not used. The distance was
  measured on it and rows were lost. A smaller one is used: its rows can all fit. A wrong one is refused only before the first scroll.
- The first read did not wait when no row was there yet, and the scroll then left the first rows behind. It waits now.
- The script waits in the page for new rows, so a scroll takes two of the 64 calls of a cell.
- An error after the first rows ends the read and is named in `stopped`. The rows are kept.
- The pause between writes has no smaller value for this, as once planned: it does not count scrolls.

## Verification Proofs
The pull request lists the commands and results for its final head. Pi 1.12.0 loaded the two files in RPC mode, and refused
the extension when the second file was missing.

A temporary test, not kept, ran a cell against Chrome: late elements, duplicates, chains, an open shadow root, a frame of the
same origin, patterns and typed text all did what the guide says.

- NOT RUN: a live turn with Codex, Claude or Antigravity, the standalone OmO binary, macOS and Windows.

## Open Gaps
- Rows of Pi and OpenCode, and answers between 16 and 32 KiB, reach the recovery without a cell id. Such a row still takes the
  oldest finished cell of its run, as before. The id would have to be read before the row is redacted.
- The Pi prompt text repeats the host's text by hand. No test compares them.
- The page script of a locator counts as a call that may have landed, also when the locator is then refused. An uncaught
  refusal can so say that nothing was sent while the cell answer lists the call.
- A role locator on a cut observation uses its one match, although the page may hold more.
- The direct browser engine does not wait for a frame between scrolling the start of a drag and looking up its end, as before. In 1 of
  200 tries the page had not redrawn yet. Desktop waits. No test covers this order on the direct engine.
