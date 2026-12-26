# A long question of an agent is not cut without a mark

Branch `fix/host-long-question`, on `fix/host-answer-without-questions` at `20533d2177`.

## Goal

What an agent asks with `goat_ask` (`request.ask`) reaches the person whole, or the agent is told that it does not fit.

## The fault

`mcp_request_ask` cut the summary at 200 characters, and nothing showed that. For a question without questions the summary is
the whole question. For an approval it could hide what is approved. `detail` was cut at 4,000 characters in the same way.

## Decisions

- A summary that is too long ends with an ellipsis inside the 200 characters, at a space near the end or between whole
  characters. The whole text goes into `context`, in front of `detail`. It is not added when `detail` already has it.
- When both do not fit in the 4,000 characters of `context`, nothing is asked and the agent gets `invalid_params` with the
  length and the limit. A `needs_human` result has no place for a note, and a person must not approve a part.
- A short summary with a `detail` over 4,000 characters is still asked, as `part2_fields_carry_what_the_host_knows` expects.
  `context` now ends with an ellipsis, so the person sees the cut. The agent is not told.
- A key is looked up before the length, so an ask that is already open stays the same request.
- A summary that fits is not changed.

## Known points

- `decision.request` cuts its title in the same way (`mcp_ops/decisions_tasks.rs:99`) and its context at line 104. A retry
  there compares both texts, so it is a change of its own.
- By reading, these cards do not show `context`, so a person sees the ellipsis there and not the whole text: a question or a
  decision in the thread and the bot chat on Android, and a question without questions in a thread on the iPhone. The web
  shows `context` for a decision and an approval, and for such a question only in the Inbox.
- Cards that show both repeat the first 200 characters.

## Proof

- `cargo test -p goat2-host --test core_behaviour an_ask_`: the tests for long texts and for texts that do not fit failed
  before the change. They cover a question, an approval and a decision, with and without `detail`, in English and Korean, with
  a joined emoji and a Korean syllable of three characters at the cut.
- On the final code: `core_behaviour` 403 passed, `bot_runtime` 134, `inbox_feed` and `pending_request_mcp` 15 and 3 with 1
  ignored. Clippy for `goat2-host-mcp-dispatch` and `goat2-host` with all targets, format, ratchets and parity are clean.
- `cargo test -p goat2-host-mcp-dispatch --lib`: 818 passed, 3 failed, 1 ignored. Two are in
  `screen::headless_browser_host_tests` and fail the same way without this change on the same machine. The third,
  `mcp::offload::tests::data_found_after_a_lost_start_leaves_the_move_unconfirmed`, passed in the run before. Of six more runs
  of `mcp::offload`, one failed with three other tests and five passed. The cause is not proven.
- NOT RUN: the whole workspace, `mcp::offload` without this change, a phone or a browser with a long question.
