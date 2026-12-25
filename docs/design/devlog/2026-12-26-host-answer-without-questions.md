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
- Several values are joined with ", ", as `answers_text` joins the choices of one question.
- The decision history (`decision.list`, `pending_request.read`) showed the raw JSON of `answers`. For such a question it
  shows the words. They come before `text`, because an agent that answers puts its reason there.
- Questions of an engine and questions with an item are not changed.

## Looked at, not changed

- An answer with neither text nor words is accepted, and the agent hears `answered`. The contract has both fields as
  optional and does not say that one is needed.
- When a parent agent answers such a question with `decision.answer`, the asking agent hears the `reason` and not the answer.
- The web cannot answer such a question. The dock and the Inbox treat it as a question whose item is not loaded.
- The machine that owns the thread does this, so a thread on a machine without this fix still loses the words.

## Proof

- `cargo test -p goat2-host --test bot_runtime question_without_questions` and the same filter for `remote_dispatch_pen2`.
  All three tests failed on the base. The agent, a running turn and a thread on another machine heard `answered`.
- The history check fails without the change in `decisions.rs`. It then shows `{"req_...":"Canary"}`.
- `cargo test -p goat2-host-core -p goat2-host-ports`: 1,499 passed, 3 ignored.
- `cargo test -p goat2-host` with `bot_runtime`, `core_behaviour`, `inbox_feed`, `pending_request_mcp` and
  `remote_dispatch_pen2`: 697 passed, 1 failed, 1 ignored. The failure is
  `a_bot_session_over_its_context_budget_rotates_once_and_a_stale_gauge_never_loops`. It is unsteady on the base too. In
  whole runs of `bot_runtime` it failed 3 of 5 times on the base and 2 of 5 times on this branch. Alone it passed 20 of 20
  times on both.
- Clippy for the three crates with `-D warnings`, format, ratchets, discipline and parity pass.
- NOT RUN: the other test files of `goat2-host`, the workspace, Windows and macOS, a real phone.
