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

## Verification Proofs
The pull request lists the commands and results for its final head. Pi 1.12.0 loaded the two files in RPC mode, and refused
the extension when the second file was missing.

- NOT RUN: a live turn with Codex, Claude or Antigravity, the standalone OmO binary, macOS and Windows.

## Open Gaps
- Rows of Pi and OpenCode, and answers between 16 and 32 KiB, reach the recovery without a cell id. Such a row still takes the
  oldest finished cell of its run, as before. The id would have to be read before the row is redacted.
- The Pi prompt text repeats the host's text by hand. No test compares them.
- Locators, waits and pacing of screen cells follow in the next pull request.
