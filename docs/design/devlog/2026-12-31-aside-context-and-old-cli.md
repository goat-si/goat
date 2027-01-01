# Aside threads: size of the context, and why an old CLI fails

## Goal
A local Aside thread shows how full its context is. When the CLI does not start a turn, the person reads why and what to do.

## Baseline & Audit Evidence
Baseline `7e3afcad7e8`, CLI 2.26.1224.1830 on macOS.

- Only the Remote Control way sent `usage_update`, so a local thread always said that no usage was reported.
- `aside session inspect <id> --json` names `session.contextWindow.usedTokens` and `totalTokens`. Eight sessions, two of them
  running, were asked with the numbers alone printed: all had both, and each answer took 98 to 175 ms.
- The engine reports the usage of a turn once, when the turn ends. Asking during a turn would show nothing earlier.
- `reply_ends_with_usage_update` is true only for Antigravity, so the update ends no step of an Aside turn.
- A failed first turn said only "aside CLI exited with status exit status: 1". The stderr parser dropped each line before the
  first call that it did not know. An old CLI writes "error: unknown option" in small letters there. The stderr of the reported
  run was not kept, so that this was its text is a conclusion.

## Decisions
- After each local turn that ended well, the bridge asks once. It asks only a current CLI, only for the Aside of this machine, and
  only while the app runs, so nothing opens. Every failure means no update.
- It asks after the turn stopped taking messages. The first version asked before that: a message sent meanwhile was refused, and
  a stop waited for the question. Now a new message starts the next turn, and it or a stop ends the question at once.
- After 1 s it gives up, and asks again after 5 minutes at the earliest.
- A refused message could fail a finished turn, before this change too. The engine read the text of the refusal first, which took
  41 ms the first time in a process, and the answer follows 50 ms after the refusal. Now the engine first puts the turn back on
  its open prompt. The host queues the refused message, and it starts the next turn.
- That was not enough when a refusal and the answer came in one write, or several refusals together: the tasks that settle them run
  in any order. Now the engine puts the turn back where it reads the answers, in the order the agent wrote them. Only an error does
  that, not a result such as "cancelled". The bridge counts its 50 ms from the sent refusal.
- Zero, null or a missing count sends nothing. A missing window is sent as 0, which the client takes for unknown.
- Unknown lines before the first call are kept, up to 4 KiB, and used only when the CLI fails without an error line of its own.
- When one of these lines is the error of an old CLI, or there is no text, the version check decides, and the turn shows the text of
  the settings page with the version. Any other text is shown as it is, with secrets taken out. Its words say nothing about the
  sign-in or a limit, because any text can stand there.

## Verification
- `cargo test --locked -p goat2-aside-acp` and clippy with `--all-targets` on macOS.
- With a fake CLI: a new session with 0, a resumed one with numbers, null, a closed app that is not asked, an old CLI.
- `a_message_or_a_stop_ends_the_question_after_an_answer` fails with the old order, for the message and for the stop, and passed 20 of 20.
- The real engine and bridge with a fake CLI, 60 turns each, a message sent at another moment in each. Before: 0 of 60 turns failed, and
  60 of 60 with 60 ms more for reading the refusal. After: 0 of 360, 120 of them with 100 ms more.
- An agent process that writes one, two or three refusals and the answer in one write, 60 turns each. Before: 59, 58 and 60 failed.
  After: none. This needs a runtime with several threads. `steered_prompt_rpc_error_rolls_back_to_prior_prompt_and_cancels_only_steer`
  fails without the change.
- NOT RUN: a real Aside turn, Linux, Windows, the gauge on a screen.

## Known limits
- A session on another machine (`--host`) shows no size.
- The end of a turn waits for the answer, about 0.1 s. A failed or stopped turn shows no new size.
- An agent that answers the open prompt first and refuses the newer one a moment later can still fail the turn. In one write it does not.
- A message sent in the moment the CLI ends is still refused, and starts the next turn from the queue of the host.
- The time limits of the short questions end the CLI, but not processes it started.
