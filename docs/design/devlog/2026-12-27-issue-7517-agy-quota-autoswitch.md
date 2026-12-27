# Antigravity quota stops: match the CLI's own error step (2026-12-27)

Issue #7517. Branch: fix/antigravity-individual-quota-autoswitch, from goat2 929b8d5042.

## Where it stood

The first fix landed in b647ab1ddf (#7547, carrying #7528), after the Nightly in the issue (178047d8e1f6). It reads agy's
"Individual quota reached" notice from the last message of a prompt that ended normally. Its raw answer had not been
captured. See 2026-12-27-hub-standby-off-release-and-agy-quota-answer.md.

## What agy 1.6.4 sends

Observed with the real CLI (agy acp, version 1.6.4, a scratch home, a fake API key and a local model server that
answers HTTP 429). No account was used.

- The error is one agent_message_chunk with a step-N message id and the text "\n⚠ {error}\n". The prompt then answers
  {"stopReason": "end_turn"}. No field marks the error.
- When the model itself writes the same notice, the chunk carries the model's text as it is, without those line breaks.
- With an API key the error is the API's: "agent executor error: generating and executing: Error 429, Message: ...,
  Status: RESOURCE_EXHAUSTED, Details: [...]".

Read from the binary: the format string of that chunk, and the phrases for which agy stops at once. Besides
daily and billing limits these are "individual quota reached", "third-party quota reached", "5-hour usage limit reached" and
"5-hour third-party usage limit reached".

## Gaps in the first fix

- The other three limits ended the turn as completed, so no other account took over.
- So did every quota stop of an account with an API key.
- "5-hour usage limit reached" was no quota stop as a prompt error (-32603) either. That restarted the process.
- An answer that repeated the notice word for word counted as a limit. The first fix listed this as a known limit.

## Decisions

- An answer counts only in the exact shape of an error step, line breaks included. last_reply no longer trims, and
  answer_usage_limit is its only reader.
- Inside that shape: one of the four limits with only the sentences known to follow it, or the API's 429 with
  RESOURCE_EXHAUSTED. GOAT 1 also reads "RESOURCE_EXHAUSTED (code 429): ..." from agy 1.5
  (AntigravityTurnOutcome.ts), so that form counts too. Other error steps are unchanged.
- The projector keeps the last message as it came on the wire. Before, an echoed prompt in an earlier message or a line break in a
  chunk of its own could remove the first line break.
- As a prompt error, only the four limits by name are new quota markers. "usage limit reached" alone would also match a context window error.
- The host needed no change. Its failover does not depend on the provider, and account_moves.rs covers switching
  off, keep and ask, every account used up, one continuation, and API key accounts. The continuation tells the agent to check
  whether a step already ran before it repeats it.

## Known limits

- A model reply that is exactly the notice with one line break before and after it still counts as a limit. The wire does
  not tell the two apart.
- An agy version that frames its error steps in another way is not recognized. Only 1.6.4 was checked.
- The text for an account signed in with Google comes from the issue. The sentences after the three other limits
  were not observed. Unknown sentences leave the turn completed, as before.
- GOAT 1 reads the error step from agy's session database, which also tells a repeated notice apart in every case and
  reports errors that are no quota stop. This change does not do that.

## Verification proofs

Code at 68a4ddb82a, Linux x86-64.

- Red first. On 929b8d5042 the third-party notice ended as Done and the repeated notice ended as a failed turn. The 5-hour limit, the
  agy 1.5 form, the two lost line breaks and the unrelated usage limit each failed before their fix.
- cargo test -p goat2-engine-acp: 1306 passed, none failed.
- cargo test -p goat2-host --test account_moves --test account_health: 34 passed. The machine has no libstdc++ on the
  linker's path, so LIBRARY_PATH named the installed one for this command.
- cargo clippy -p goat2-engine-acp --all-targets with warnings as errors, cargo fmt --all --check, check-layers --manifests,
  check-ratchets (no ceiling raised), check-discipline and git diff --check: passed.
- Independent review of 745993a227 (gpt-6.1-terra, xhigh): no P0 or P1. Its two P2 findings, the lost line break and the broad marker,
  are fixed in 68a4ddb82a. That commit had no second review.

NOT RUN: a real account at its quota, a real switch between two Antigravity accounts, Windows and macOS, the full workspace suite.
