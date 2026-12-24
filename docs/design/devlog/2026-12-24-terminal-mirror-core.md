# Terminal mirror: core safety and terminal primitives (PR-H1a)

## Goal

The parts under a mirrored cloud-agent CLI that must be right before anything shows or answers it: agents never read its raw
output, nothing is typed on a screen that has moved, no secret leaves the host, and silence is never reported as done.
Contracts, drivers, dispatch and the apps come in the next slice (PR-H1b). Nothing here is reachable from a client yet.

## Baseline & Audit Evidence

- Baseline: `goat2` `f8beaae65c` (2026-12-24).
- Reported: the design was audited before this slice; its findings are the numbered requirements this entry follows.
- Observed with a private hc 0.1.23 core (own state, config and socket), one program per frame:
  - Only `:` separates OSC 7501 fields. `msg` and `title` are base64, with or without padding.
  - A field with a character outside letters, digits and `._-/+=` is dropped and the record stays. An unknown `kind`, a
    `progress` above 100 and a field without `=` are dropped too. The last of a repeated field counts.
  - Text that is not base64, not UTF-8, holds a control character or is longer than 2048 bytes (192 for a title) rejects the
    record.
  - `terminal.read` with `lines: 0` answers `how: "screen"`. Its reply has no output position.
- Observed on the baseline: `:` frames were rejected as `InvalidState`, and `read_for_mcp` returned a `role=mirror` buffer.

## Decisions

- **`:` frames follow hc exactly**, `title` included, so the raw parser and hc's `status` events never disagree on one frame.
  A frame that starts with its state shows its delimiter. In any other frame it is the character that leaves the state in a
  field of its own, and `;` when both do.
- **A mirror shows only its program.** `TerminalLaunch::display_args` is ignored for `role=mirror`. `TerminalInfo::foreground`
  has pid, name and folder, and leaves out the argv hc reports: after the relay it is the CLI's real argument list.
- **`TerminalService::write_guarded` keeps its meaning.** goat2-host-ws calls it with a guard of its own, so the checked writes
  are `paste_at_revision` and `enter_at_revision`. Both need the typing lease and use its input ledger.
- **The Enter gets its own screen revision**, read after the paste was drawn, because the paste itself moves the output. Any other
  input voids it. An interrupt does so on arrival, before the write gate and even when the lease refuses it.
- **Output that arrived but is not in the buffer yet counts as movement.** The client counts the events it hands to a stream and
  the attach counts those it took in.
- **`read_for_mcp` and `write_for_mcp` answer `NotOwned`** for a mirror, which the MCP surface already maps to a refusal.
- **Rest within the first 30 seconds is unknown**, also after work was seen. Prompts, work and exits are reported at once.
- **A blocked report without a kind, or for a sign-in, is a question**, never an approval.
- **Approve needs everything that it decides about.** Redacted, cut, disguised (control or invisible characters) or unread text
  leaves only declining, for questions too. The caller says whether a command, the question alone or something it could not
  read is at stake. `TicketBook` applies the same rule with the terminal's own redactor, so a caller cannot skip it.
- **The values the CLI was started with are matched without spaces, breaks, frames and marks**, in part as well, so the layout never
  decides whether one is found.
- **Every finding only adds.** The shared rules look at each row alone and joined to up to seven rows below it, with and without
  a space where a name can end, and in five readings of the marks before a row. They always see the original text, and a finding
  marks characters of it as hidden. Before review round 8 a join rewrote the text for the next one, so it could take away the name
  that showed the next secret. Rounds 7 and 8 both found leaks that came from this. Known values
  and private key blocks are places in the original text too: round 9 found that replacing them first had the same effect.
- **The shared rules look for the live values of the whole process first.** One that is a plain word, such as a database's password
  that is also its name, would hide the name of another credential. So a text with such a value is also searched with letters of
  that value in the other case: the rules know names in any case, and every rule still sees what stands around. A link is also
  decoded from its original address then, and can lose its whole query.
- **What is held back of a growing text still counts.** All of the text so far tells what is hidden, and the cut only limits what is
  shown. So a cut can never take away the end that tells what a secret is.
- **Where a wrapped secret ends is not always certain.** The redaction then hides more: a key that ends its row can take the
  first word of the next row with it.
- **The redaction takes drawn text only.** hc's screen reply has no escape sequences, which the real-core test checks. Output that
  still moves the cursor between its characters is hidden whole: two attempts to guess what such moves mean both leaked.
- **The width of a row is a range.** Marks and joined pictures take a different number of cells from program to program, so an
  uncertain width never ends a wrapped secret.
- **Marks before a row (`> `, `# `, `+ `, `- `, bullets) can belong to a gutter or to the text.** One that touches the text can
  be a diff's (`-eyJ...`) or its own (`--token`), and nothing in a row tells which. So every reading is tried. The first of the
  joined rows has its own reading, because a line that the terminal breaks has its gutter only there.
- **A row never counts as something new because of how it starts.** A name there can also be the rest of a cookie or of a
  password. The next credential loses its name beside a hidden value, and its value stays hidden.
- **A header such as `Cookie` is hidden with every row it can go on to**, up to the next row that starts with a field name and a
  colon, or the end of the block. A header value that goes on in a row starting with such a word is shown from there.
- **A growing address with a user name waits for its `@`**, because only that tells that it holds a password.
- **A token that starts with `eyJ` and reaches the end of its rows is hidden from 20 characters on.** Its rule needs the last
  part, which can be any number of rows away.
- **A mirror's window title is not in `TerminalInfo`**, because a CLI can put its task there.
- **Residual risk:** output the CLI printed that has not reached the host cannot be seen by the writer's check. hc has no
  write that depends on a position. What the shared rules do not know is shown: they have no rule for an unquoted `name:
  value` (such as `x-api-key: ...` or `password: ...`) other than the authorization and cookie headers. A secret that they do
  know, and that is in no known value, is shown in two cases. Its first characters have scrolled off the screen, so it has no
  shape a rule could recognise (key data without a marker is found from four full rows on). Or it is wrapped beside another
  column of text, so its parts are not next to each other. A token of exactly the shortest length its rule takes can also be
  shown when its last character is a `-` that starts the next row before a space, where it looks like a bullet.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/cloud-mirror-h1a-terminal-safety-core` | PR-H1a lane | `goat2-host-terminal`, `goat2-host-cloud` `terminal_mirror` | see the PR |

## Verification Proofs

- RED on the baseline: 3 of the 4 OSC parity tests and the mirror MCP test failed.
- RED against naive bodies (checks switched off): 8 of the first 13 mirror and guarded-input tests and 22 of the first 34 `terminal_mirror`
  tests failed. Without the input count, the ledger answered that an Enter which was never sent had been written.
- `GOAT2_HC_SMOKE_BIN=<hc 0.1.23> cargo test -p goat2-host-terminal --lib -- --ignored real_hc_mirror`: 3 of 3 runs passed
  (process facts, stable read, paste and Enter, status parity of two real frames).
- Independent review, round 1 (Opus 5.6, high, on `5ae4b5d2f3`): 0 P0, 6 P1, 7 P2, each shown by a probe or a code path. Four P1
  were secrets that leaked by layout (rows narrower than their neighbours, more than 32 rows, a key without its first row, a
  second encoded secret in a link), one was invisible characters in an approvable command, one was the raw window title. All 13
  are fixed with a test each. The two terminal findings were reproduced as failing tests first.
- Independent review, round 2 (same model, on `a794bfb7a7`): 0 P0, 3 P1, 3 P2, all in `redact`. P1: `growing` panicked when a
  character of more than one byte stood before a held-back value, the end of a known value was shown below a fixed row, and a
  certificate cut short covered the private key after it. P2: one reading of cursor moves for the whole text, numbered key rows,
  and quadratic time on long unbroken rows. All six are fixed. Five have a test that failed first; the time was measured.
- Independent review, round 3 (same model, on `ecb0311bc0`): 0 P0, 4 P1, 4 P2. The P1 were all in `redact`: cursor moves inside a
  key, the end of a key after a shortened certificate, numbered key rows in `growing`, and a wrapped secret after combining marks
  or joined emoji. P2: names in a numbered list taken for a key, quadratic time on cursor moves, the xterm `modifyOtherKeys` form
  of Ctrl+C, and a stray `;` in a `:` frame. All are fixed. Each has a test that failed first, except the time, which was measured.
- Independent review, round 4 (same model, on `6b0376a630`): 0 P0, 2 P1, 5 P2. P1: a wrapped secret under a prefix that every row
  repeats, as in a quote, and a PGP private key without its end marker, which has an empty row before its data. P2: a secret
  beside another column (stated above), rows with two line numbers, Ctrl+C with lock keys or other layouts in the kitty form,
  approvable commands with a no-break space, and quadratic time on repeated markers. All others are fixed, with tests that
  failed first; the time was measured.
- Independent review, round 5 (same model, on `38bb36b350`): 0 P0, 2 P1, 1 P2. P1: a panic on commands that name key markers
  (`sed '/-----BEGIN/,/-----END .../p'`), which the round 4 fix had brought in, and a wrapped token in a diff whose marks touch the
  text. P2: known values that hold a mark themselves. All are fixed with tests that failed first.
- Independent review, round 6 (same model, on `aa5f359cfc`): 0 P0, 2 P1, 2 P2. P1: a flag alone on a row under another flag lost its
  dashes and with them its value's protection, and a token on one line of a diff was shown when the terminal wrapped it. Both came
  from choosing one meaning for a mark. P2: a subtraction that could underflow, and quadratic time when every row ends in
  something hidden. All are fixed, with tests that failed first except for the time.
- Independent review, round 7 (same model, on `f106971c50`): 0 P0, 1 P1, 2 P2. P1: a hidden value at the end of a row could take the
  name of the next credential with it, whose value was then shown. P2: a run of different marks was taken for a gutter, and a name
  inside quotes opened a value. All are fixed with tests that failed first.
- Independent review, round 8 (same model, on `cbe0978f6a`): 0 P0, 3 P1, 2 P2, all regressions of the round 7 fix. A row that starts
  with the name of a credential was taken for something new, so wrapped cookies, flags broken inside their name, address
  parameters and passwords made of such words were shown. P2: this entry left those cases out, and `<` was no known mark. The
  part that joins rows was then written anew, as "Every finding only adds" says. All inputs of the earlier rounds are tests.
- Independent review, round 9 (same model, on `fbc32ac86b`): 0 P0, 2 P1, 2 P2. P1: a known value that shares its first characters with
  another credential took them away, and the rest was shown; and a known value that wraps made its row look wider, so a later
  secret was not followed to its end. P2: a command with a broken key marker was shown with its characters moved and could be
  approved, and the fields after a header were hidden. Fixed with tests that failed
  first, but round 10 found the first P1 and the header fix incomplete.
- Independent review, round 10 (same model, on `db3ad8ecf3`): 0 P0, 2 P1, 4 P2. P1: the new hold-back of an address could move the cut
  into a secret above it, which was then shown while the text grew; and a plain word registered by another part of the process still
  hid the name of a credential. P2: quadratic time with live values, the field after a header when a request line stands above it, a
  growing password that starts with digits, and three claims in this entry. Fixed, with tests that failed first except for the
  time, which was measured, but round 11 found the second P1 incomplete.
- Independent review, round 11 (same model, on `960d4c5616`): 0 P0, 1 P1, 4 P2. P1: a live value that is a plain word still hid the
  name of a credential after "basic" or "Bearer". P2: the same in an encoded link, a long value cut short by the search in pieces, a
  growing address that breaks between its slashes, and claims in this entry. All are fixed with tests that failed first.
- Layout fuzz (a throwaway program, not in the tree) on the final code. A leak is 12 letters and digits in a row of a secret that is
  hidden when unbroken, on the full screen or at one of three random points while it grows. 215,169 checks, 0 panics, 0 leaks. In
  31,367 of them the redactor was started with a value that shares up to 20 characters with the secret or stands beside it, 2,387
  have an address after the secret and were grown in up to 80 steps, and 98,192 have plain words such as "password" as live values,
  in rows, lines and encoded links. The last kind finds the P1 of round 11 in the commit before:
  - 32 kinds of secret and known values with and without marks, wrapped by cell width or by words at 14 to 113 columns, after
    Korean, Japanese, combining marks and joined emoji, with 28 kinds of frames, prefixes, touching marks, bullets, line numbers
    and marks at the end of a row, or on one line of a diff or a search result. Among them are cookies and other headers with
    several pairs, address parameters, and passwords made of words such as "secret" and "token";
  - blocks of 2 to 4 credentials next to each other in 23 forms, in commands, settings, JSON, addresses and headers;
  - commands with a secret flag at any place, and a key in JSON, whole or cut;
  - private key rows, whole or cut, with and without markers, with 11 kinds of gutter, some after a certificate or armor headers.
  - Beside them texts of key markers in random order, for panics only.
- A test in the tree puts every pair of 12 credential forms next to each other at 6 widths and with 3 prefixes.
- On the way the fuzz found leaks no review had: a dot before a long token was counted as one of its dots, a row of a growing
  secret that looks like a word released the rows above it, an end marker that was still growing or wrapped was not
  recognized, a second token shape inside a long token took away the edge where it starts, a name that is itself broken lost its
  value, the middle of a key in JSON was shown, and a joined row looked wider to the rows below it. All are fixed.
- 10,167 windows of 40 rows from repository files: 9 hide more than the shared rules alone.
- Time of `screen` in a release build for 800 rows of 90 characters: 1 to 580 ms by content, and 3.6 s for rows that are filled with a
  live value. `growing` takes up to twice as long. Both grow with the length of the text, measured at 200 and 800 rows.
- The results of the gates on the head are in the PR.
- NOT RUN: `real_hc_older_core_*` (needs an older hc), a load proof, Windows.

## Open Gaps

- PR-H1b wires this to the contracts, the drivers and the apps, and reads the start time of the child process for tickets.
- The MCP listing shows that a mirror exists (handle, status, exit code), never its output. PR-H1b decides whether to list it.
- PR-H1b must call `ActivityReducer::tick` every few seconds: a gap above 10 seconds is read as sleep and voids tickets.
- The shared `basic-auth` rule takes any word of 8 or more characters after the plain word "basic" for a credential, so
  `basic api_key = value` leaves the value in sight everywhere else in GOAT. Only the mirror works around it. The fix belongs in
  `packages/secret-redaction/rules.json` and is not part of this slice.
- A tab in a pasted task is refused with the other control characters.
