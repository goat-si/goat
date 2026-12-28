# Empty thinking loops, policy refusals, the catch-all retry and the one-hour cache

## Goal

A turn that only thinks in empty blocks ends by itself. A refusal by a provider's content policy looks and ends the
same on every engine. A Cursor request that fails without a reason is tried once more. Long Claude turns keep their
prompt cache.

## Baseline & Audit Evidence

Baseline `0cfe3c90`. The engines drive vendor CLIs and call no model API themselves, so each rule sits where the CLI
reports or accepts it.

- Observed in code: no engine counted empty thinking blocks. The Claude driver ended a result with
  `stop_reason: "refusal"` and no error flag as `Done`. ACP knew only the word `refusal`. Pi reported a refusal as
  "reported a model error." without a code. Nothing matched `invalid_argument`, and nothing set a cache lifetime.
- Observed in `@earendil-works/pi-ai` 1.12.0: `rawStopReason` carries the provider's own word; the error texts are
  "Provider finish_reason: ...", "Provider stopped with: ..." and "The model refused to complete the request".
- Reported by Claude Code's documentation (<https://code.claude.com/docs/en/prompt-caching>): the order of the cache
  settings. `ENABLE_PROMPT_CACHING_1H` ranks below every other explicit choice.
- Reported by Cursor users (<https://forum.cursor.com/t/always-bad-request/148594>): the text
  `ConnectError: [invalid_argument] Error`. It can also have a lasting cause, so there is one retry only.

## Decisions

- Only finished thinking blocks count. An empty delta is a sign of life in Pi (existing test).
- ACP gets no loop guard: it has no start or end of a thinking block, and an empty chunk can be a keep-alive.
- Claude's process is ended on a loop, as a stop does. Pi is told to abort and is ended after 5 s without an end.
- The retry needs the whole text to match, and is given up at the first update, request or extension notification
  of the agent. The second write asks the memory send gate again.
- While Pi stops for a loop, and while an ACP prompt goes out again, a steer is declined, so the host queues it.
- `ENABLE_PROMPT_CACHING_1H=1` is a launch variable. It also covers subagent requests.
- A policy refusal is `provider_error` with code `policy_refusal`, not retryable.

## Verification Proofs

An independent review (Claude Opus 5.6, high) approved `3026f8d7` without a P0 or P1. Its four P2 findings and the three P3
findings about the second ACP prompt are fixed in the commit after it.

The results are in the pull request body, by command and commit.

## Open Gaps

- An effort raised in a running Claude process keeps the cache lifetime of its launch.
- Pi's `PI_CACHE_RETENTION=long` is not set: it would also ask OpenAI for 24-hour retention.
- The OpenCode and Codex engines are outside this lane and do not use the shared refusal rules yet.
- NOT RUN: a live refusal, a live loop and a live Cursor failure.
