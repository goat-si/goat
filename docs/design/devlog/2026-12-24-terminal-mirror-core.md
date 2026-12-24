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
  A frame that starts with its state shows its delimiter; in any other frame a `;` decides.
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
- **The values the CLI was started with are matched without spaces, breaks and frames**, in part as well, so the layout never
  decides whether one is found. The shared rules see rows joined again, whatever their width.
- **Where a wrapped secret ends is not always certain.** The redaction then hides more: a key that ends its row can take the
  first word of the next row with it.
- **A token that starts with `eyJ` is looked through for 16 KiB.** If it goes on after that, all of it is hidden, so the limit
  cannot show anything.
- **A mirror's window title is not in `TerminalInfo`**, because a CLI can put its task there.
- **Residual risk:** output the CLI printed that has not reached the host cannot be seen by the writer's check. hc has no write
  that depends on a position. The rest of a secret that is in no known value and whose first characters have scrolled off the
  screen has no shape a rule could recognise (a private key is still found by its rows).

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
- Layout fuzz (a throwaway program, not in the tree), after those fixes. A leak is 10 characters in a row of a secret that is
  hidden when unbroken, on the full screen or while it grows.
  - 1,000,000 screens with 10 kinds of secret in random words, broken by width or by words at 12 to 111 columns, with and
    without frames: 0 leaks. 1,000,000 ordinary texts: 0 changed.
  - 60,000 screens and 240,000 growing texts with a known value or a key below fixed rows, after wide characters, in two
    columns: 0 leaks, 0 panics.
  - On the way it found two leaks no review had: a dot before a long token was counted as one of its dots, and a row of a growing
    secret that looks like a word released the rows above it. Both have a test that failed first.
- Time of `screen` in a release build for 800 unbroken rows of 92 characters that start with `eyJ`: 8 to 130 ms by content, and it
  grows with the length. The slowest case took 1.9 s before.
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
