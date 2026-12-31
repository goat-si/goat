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

- A plain CSS locator still takes the first of several matches. The cell cannot count them: a script in the page makes GOAT
  refuse a later secret fill there, so a CSS click that opens a login form would block the login. A review of the first
  version found this. The host has to count, in `query_selector.js` and the code that calls it.
- A CSS locator acts first and waits only after the host found no element and sent nothing. A hit costs no extra call. The
  host does not wait for selectors such as `[href*="/cart"]`, so there the action itself asks again.
- The names in a refusal are whole or left out, because the host cannot recognise half a secret. A field
  gives its label, never what it holds.
- The page script is a file of its own. The pattern matcher is left out unless a step has a pattern, because the host
  checks every byte of an expression.
- The refusal of several CSS matches, held keys, held mouse buttons, paste and pacing need host changes and follow separately.

Request wait (third pull request):

- `tab.waitForResponse` needs only the cell, because each recorded request already has a rising number. It asks for the cursor. A
  default would have to guess whether a request that ended just before the wait belongs to the action.
- It takes the first request with a status or a failure. One that started earlier and gets no answer would block it otherwise.
- It leaves out CORS preflights. A review found that a preflight answered with 204 hid the real request, which had failed: the
  request had the lower number, so the next wait skipped it.
- The numbers start again when a tab slept or was claimed again. A wait that ends without a match checks for
  that. It does not notice a restart once the new numbers have passed the cursor.
- On a page with more than 200 requests between two looks, the one that was waited for can be gone. The wait then ends as a timeout.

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
