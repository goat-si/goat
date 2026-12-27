# Answers to a question that is only its summary

Branch `fix/host-answer-without-questions`, base `goat2` at `926720eed4`.

## Goal

An agent may ask with `goat_ask` and give only a summary. What the person answers reaches the agent, also from a phone
that is already installed.

## The fault

Such a request has no waiting item and so no question id (`mcp_ops/attachments_requests.rs`, `mcp_request_ask`). Android and
iOS use the request's id in its place (`GoatBotQuestionModels.swift`). Where a client then sends only `answers`, the host
looked for questions, found none, ignored `answers` and told the agent `Answer: answered`. The person saw no error.

## Decisions

- `resolve_inner` puts the words of `answers` into `text` before it records the answer, when the question is an agent's own,
  has no item, and `text` is missing or blank. The delivery to the agent, the thread log and the Rust client core
  (`project_request_resolved`, which reads only `text`) then have them. A text with words in it stays as it is.
- `answers` stays in the log as it was sent. The web timeline reads it first.
- Several values of one answer are joined with ", ", as `answers_text` joins the choices of one question. Several answers
  keep their names (`channel: beta, version: 2`). One alone goes without, because phones name it by the request's id.
- Numbers, true and false are words. An object that is not `{answers: [..]}` becomes its compact JSON. `null`, an empty
  list and an empty object stay no answer.
- This also changes `answers_text` for questions with ids, for an agent's own question and for one that was answered after a
  restart. What was told as `(no answer)` is now the number, true, false or JSON, and a list keeps the numbers in it. Texts,
  lists of texts and `{answers: [..]}` read as before.
- The decision history (`decision.list`, `pending_request.read`) showed the raw JSON of `answers`. For such a question it
  shows the words and the reason of an agent, each once. In a log from before, the reason is the whole `text`. The history
  then puts the words of `answers` in front.
- When a parent agent answers with `decision.answer`, its `reason` used to be the `text`, so the asking agent heard the
  reason and not the answer. `answer_item` now writes the words, and the reason as a note below, as `answers_text` does. It
  serves a parent on this machine and on another one. The general match does not do this, because a phone may send the
  same words in `text` and `answers`.
- What an engine gets for its own question is not changed.

## Looked at, not changed

- An answer with neither text nor words is accepted, and the agent hears `answered`. The contract has both fields as
  optional and does not say that one is needed.
- `decision.answer` refuses a blank `reason` when it reads its arguments. An answer without a reason can only come from
  inside the host.
- The web cannot answer such a question. The dock and the Inbox treat it as a question whose item is not loaded.
- The machine that owns the thread does this, so a thread on a machine without this fix still loses the words.

## Proof

- `cargo test -p goat2-host --test bot_runtime question_without_questions` and the same filter for `remote_dispatch_pen2`.
  All three tests failed on the base. The agent, a running turn and a thread on another machine heard `answered`.
- `a_parents_answer_to_a_question_without_questions_brings_the_words_and_the_reason` and the agent's case on another machine
  failed before the change in `answer_item`. The worker heard only the reason.
- The same words in `text` and `answers` already arrived once. With the note written in the general match, that case fails
  here and on another machine.
- Numbers and names failed first. The worker heard only the reason, and the bot heard `Canary, Edge`.
- Each check for a question without questions was taken out once, in `resolve_inner`, in `asks_without_questions` (the item
  id) and in `answer_item`. The tests for questions with ids then fail.
- The history check fails without the change in `decisions.rs`. It then shows `{"req_...":"Canary"}`.
- On this head: `cargo test -p goat2-host-ports asks` with 124 passed, and `bot_runtime` with 134 passed.
- On `0a9ae5e877`, before numbers and names: `goat2-host-core` and `goat2-host-ports` with 1,500 passed and 3 ignored, and
  `bot_runtime`, `core_behaviour`, `inbox_feed`, `pending_request_mcp` and `remote_dispatch_pen2` with 699 passed and 1 ignored.
- `a_bot_session_over_its_context_budget_rotates_once_and_a_stale_gauge_never_loops` is unsteady on the base. In whole runs
  of `bot_runtime` it failed 3 of 5 times there and 2 of 5 times on the first commit of this branch.
- Clippy for the three crates with `-D warnings`, format, ratchets, discipline and parity pass.
- NOT RUN on this head: `goat2-host-core`, the other test files of `goat2-host`, the workspace, Windows and macOS, a real phone.
