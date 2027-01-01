# Browser reads that keep a page's layout, and how they stay masked

Status: direct engine landed or in review, Desktop reader in its own PR.

## What changed

- `read_page` on the direct engine returns a page as Markdown: sentences with their links, lists, tables, code blocks, the main part first.
- Observations can be compact, and a page that is too long for one read is still followed by diffs. Desktop reports how many rows it read whole as well.

## Why masking had to change with it

A page can split a secret with a link, a line break or a box. Read as separate rows, the pieces are of little use. A reader that restores the sentence restores the secret too. The rules therefore run on the joined text, before anything is filtered, cut or paged.

- The page script sends every text node alone, with numbers for its place. Only the host joins texts.
- Texts that share a line, box, table cell, code block or inline element are searched together, with several ways to put space between them, because rules differ in the space they accept.
- A search also starts again inside a word and at a header name, because rules only match at the start of one.
- What a rule hid is found by matching the kept parts back to the text. Where that is not certain, more is hidden.
- The answer of one page is bounded as it is sent. The browser connection ends at 64 MiB and takes all tabs with it.

## Desktop

Desktop has no page script for this. It works out the same places from the browser's snapshot, which already lists slotted content where it is shown. The search is a smaller version of the direct engine's: it hides whole texts where the direct engine hides parts of them. It runs on the raw texts. A first version ran after each text had been masked alone, and half of a random set of split secrets stayed readable, because a marker in one half keeps a rule from matching both.

The first review of the Desktop reader failed it on three leaks that the direct engine did not have. A split secret was skipped when its last text also held another secret, because a text that is masked on its own was taken as done. A secret over more than about seven lines was hidden only in its first lines. Space inside one text was searched as the page has it and shown as one space. A hit is now skipped only if masking each text alone gives the same result as masking them together, and texts are searched both as they are and as shown.

The second review failed it on secrets that a rule recognises only at their end, an address with a password or a quoted value, over more than six lines. The search had a limit of lines. Now each line or box is searched whole once from its start, and the short searches from every later line only try what that one cannot see. This also made them cheap enough for a highlighted code block of 1,000 lines, which was hidden before.

The third review found one more: an address right after a line that ends in a digit is no start of a word for the whole search, and the short search ended before the @ behind a long password. A short search now stays open while an address does. The random test had never made such a page, so a second one puts everyday lines, line numbers and links around wrapped secrets.

A text that is too long is masked further than it is shown, so that masked secrets do not make it shorter, and what stands close to the cut goes.

Chrome needs about 30 seconds to list a code block of 80,000 lines on Desktop, with or without this change.

## Text drawn as dots, and options

- The direct engine delivered text that a page draws as dots outside a field, also inside names. The page script now replaces it where a text enters. A text in the slot of a closed root looks plain to the script, so its words are taken from the browser snapshot, also in frames of another site, and masked everywhere, as a known field value is.
- On a page with such a text, a wait trusts only the masked observation. The page script would confirm a guess that holds the words before a hidden number and its first digit, and so give the number away digit by digit.
- Test Chrome keeps a frame of another site in the process of the page. The leak in such frames showed only with --site-per-process, which GOAT2_DIRECT_CDP_TEST_BROWSER can add through a small wrapper script.
- A list shows at most 50 options, numbered as selecting by index counts them. Hidden ones are left out and still counted. The chosen one keeps a place.
- There is no hash of the options that are not shown. It would tell whether a guess at a hidden label is right. The row says how many more there are.
- A list with a hidden label shows no option at all. With a PIN of 0730 known, only "07" of the hours and "30" of the minutes were hidden, which spelled it.
- Options use only what the texts of a page leave of the text budget, and a page read has none. In a first version a table with a country list in each row lost a third of its text.
- The rule for a password in an address did not match after a digit or a plus sign. Any character but a letter may now stand before the address.

## Names, labels and what comes first

- Every button, option, menu item and titled picture has a name now. A submit button without words is named as the browser draws it.
- A page often hides its upload field, checkbox or radio button and shows only the label. The label is now the row of that control when it holds nothing else to use.
- The hand cursor is inherited, so each text in a button looked clickable. What is in a button, a link or an option no longer says so. In a card each text still does, because the card itself has no row.
- A first version gave a card one row with its words. A review found that this row stood between the halves of a secret and stopped the masking, repeated digits of code fields, and showed text that is never drawn. The row is gone.
- A name is made of what is drawn: no transparent text, no custom text boxes, and the shadow content of a component in place of its hidden children. The page marks where each text in a name begins and ends.
- Reviews found one shape of this leak after another. 700 random pages that split a secret over 20 kinds of elements, with new names between them, showed the rest at once. Run on the base and on the change, no page may show more parts of the secret than before. The first run found 60 that did, the last one none, and 114 pages leaked no more.
- The next review still found seven leaks in kinds of names those pages did not have. A second version let any name stand between two parts of a secret. On a number pad it hid just the digits of the code, which tells the code, and in a page read the new names stood between the halves.
- Now the texts the page draws are searched in order, with the names and without them, and with the texts that only a name says and without them. Texts far apart are hidden only in names, and never for single letters or numbers. When a secret can be put together from the short texts of a page in any order, all short names that are new are hidden, so that none stands out. A page read keeps the names it had.
- A checked click on a label is refused, as before this change. The label can hold a closed component, and a script cannot see what is in there. A plain click works, and the row and the waits say the state.
- 9,000 random pages, twice, run on the base and on the change: none shows more parts of the secret than before in an observation or a read. Pages that show some part went from 4,790 to 2,129.
- What the search cannot finish is hidden. A first limit ran out on a page with 4,000 rows and 20 session cookies, and all its rows were hidden. Each text is now compared with each secret once, for all orders.
- When not all rows fit, what can be used in view stays first, then what else is in view. The choice is made after masking.
- The direct engine gives the scroll position as scrolled. The key scroll means the offset that element boxes include, and its boxes count from the viewport.

## Lessons

- Most independent reviews failed the version they read, each on a real leak or an unbounded cost.
- Hand-written cases missed leaks that a random test found within minutes. It splits known kinds of secrets at random places with random tags on real pages. Run it after every change to the joined search, and extend it with each shape a review reports.
- A fix for one spacing broke its mirror image (space before or after a line break). Each line break is now tried as the one place that needs a space. A limit of eight such breaks was itself a leak, so each break now has its own short search, which goes further while a secret reaches its end.
- The browser sends a character outside ASCII as six. A limit counted in characters let a page of Korean labels end the connection.
- A page can name a form field like a DOM property. A field named parentNode made every read of the page hang until its deadline. Fixing one name at a time missed others, so the script now takes everything it asks an element for from the prototype.
- A rule can depend on what follows a secret. A key that is not masked before a letter was delivered when a link came right after it, so searches also end where a text ends.
- Every new spacing also finds things that are no secret. A row of plan names, Basic, Standard and Premium, looked like the credentials of a Basic header. Test ordinary pages with each change as well.
- Whatever is taken out after masking can put two pieces together again. A space now stands in its place.
- Searching to the end of the text from every line made the cost grow with the square of the lines. A list of 2,500 single words used up the budget and was hidden. Rules show within a few hundred bytes, except for web tokens and addresses with a password, so only those are searched at full length.
- A shortcut in the search (skipping repeated texts, cleaning addresses first, a fixed window) was the cause of a leak three times.

- A list of 3,000 links used up the budget and was hidden whole. What was searched before the budget ran out is safe, so only the rest is hidden.

- A refusal can leak like an answer. A wait gave no reason for a right guess of a hidden text and "text_not_found" for a wrong one. A wait that may not ask about its own text now says what the page says to a text it does not hold.
- A name joins the texts of an element without a space. A code with each digit in its own closed slot was hidden digit by digit and read whole in its heading. A copy of the joining rule in the host missed most real components, so the page script marks each short text and the host judges it by itself.
- A check of a value compared the whole text of an element and confirmed a number drawn as dots inside it. Where a guess is compared, everything it is compared with has to be looked at.
- The same leak came back through an unmet address, a load state and a broken selector, because two paths each made their own answer. Both now end through one function. Compare the whole answer of a right and a wrong guess under every other condition a wait can have.

## Known limits

- A page with more than 2,000 different words drawn as dots in closed slots is not read, and a frame of another site with more than 64 is left out.
- Beside a text drawn as dots in a closed slot, a wait or a check of a value for words that stand in several elements, or for a name, is never met.
- A wait refuses with tab_closed on a page that is not read because of these limits.
- A public word below the view that is also part of a secret is reported as not found, where another word is reported as out of view.
- A wait for a text takes up to three more snapshots, about two seconds more on a page of 20,000 rows in a debug build. When it runs out, its elapsedMs is never more than its timeout.
- The evaluate tool returns what the page's own script can read, also text drawn as dots.
- Choosing the options of a list one by one can show which one is part of a known secret.
- Each frame of another site in the page's own process takes its own snapshot. On a page of 120,000 nodes with 14 such frames some are left out.
- A rule that needs a name and its value does not see them when they are two options of a list.
- A text in a closed slot that changes between the page script and the snapshot can be read once. A hidden label with such a text still names its button.
- A common word that is also drawn as dots in a closed slot is hidden wherever it stands on the page.
- Fixed secrets split over sibling paragraphs, separate table cells or separate frames come out in pieces, as in an observation.
- Harmless text beside a secret can be hidden with it.
- A page with about 64 MB of text or title still ends the browser connection, because opening it and the snapshot for closed shadow roots return the whole page.
- A private key without its END line whose lines are separate boxes is not recognised, nor is the body of one whose BEGIN line is itself broken.
- Credentials after the word Basic that a page breaks into pieces that all look like names (amlk, Yjpx, Umxv) are shown, so that rows of plan names stay readable. Behind Authorization: they are hidden. A row after the word Bearer is hidden, whatever its words are, and so is a row after Basic when one of its first items is no plain name (10GB, Go, JavaScript).
- A known password with several spaces is not recognised when some of its line breaks stand for a space and others for none.
- A paragraph of about 4,000 letters that each have an element of their own is hidden and reported as cut.
- An editable form with a field named like a DOM property can make a page refuse every read.
- An observation can cut a text that masking makes more than eight times shorter without reporting it as cut.
- A word like Bearer that is broken over more than three lines is not recognised as the start of a token by the direct engine.
- The direct engine can show the first part of a web token that stands where a single text of more than 100,000 characters is cut. Desktop drops what stands close to such a cut.
