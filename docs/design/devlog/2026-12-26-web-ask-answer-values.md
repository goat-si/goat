# The web timeline shows what an agent answered

Branch `fix/web-ask-answer-values`, base `goat2` at `926720eed4`. The host side is `fix/host-answer-without-questions`.

## Fault

`askAnswer` (`packages/goat2-client/src/askAnswer.ts`) read only texts. A number, true, false or an object was left out of the
"Answered" line. When nothing else was answered, the reason in `text` stood there as if it were the answer. When a text was
answered, the reason was never shown.

## Decision

- The words follow `answer_words`, `words_without_questions` and `recorded_words` in `crates/goat2-host-ports/src/bot/asks.rs`.
  Blanks around a text and empty entries of a list are left out, as before.
- Several answers carry their names only for an agent's own question without an item. Questions with ids read as before.
- `text` is taken apart into the answer and the rest. The rest is the note. The answer counts as said once more also with
  other commas, lines or letter case, because Android puts every answer on its own line.
- Beside answers of a question with ids the text is a note also when none of them holds a value. The host tells the agent
  "(no answer)" and the note there.
- A decision shows the reason too, because the host records it in the same field. A phone sends the chosen option there, which
  shows once.
- The host's mark for a note becomes a translated "Note" (`ux.runtime.askAnswer.withNote`).

## How a question ended without an answer

Every `cancel` read "Dismissed", and `expired` and `withdrawn` read "Closed". No client sends a text with `cancel`. The host does
when a run ends, an engine closes the question or after a restart (`HOST_CLOSES` in
`crates/goat2-host-ports/src/bot/decisions.rs`).

| Outcome of a question or decision | Words |
|---|---|
| `expired` | Expired |
| `withdrawn` | Withdrawn |
| `cancel` without a text | Dismissed |
| `cancel` with a text | Question closed |
| `decline` | Declined |
| one this client does not know | Question closed |

- The words exist in all nine languages (`handoff.status.*`, `botChat.questionClosed`). Every other kind of request reads as before
  in the timeline of a thread.
- In the bot chat the message that tells the bot about it replaced the line by "Question closed", or by "Answered · decline"
  for a declined question. The line of a question without an answer now stays as it is.
- An agent's own approval keeps its line in the bot chat too, "Approval request: ... · Approved". It was replaced by
  "Answered · accept".
- When the question is not in the loaded part of the log, the bot chat says "Request closed" for a declined, expired or
  withdrawn one ("Question closed" before the follow-up below). A declined one read "Answered · decline", and for the other two the bot chat left the line out. How it ended comes
  from the loaded outcome. Without that, the exact word "decline" in the message to the bot counts as declined.

## Follow-up: words shown twice, and words cut off

- A phone sends the answers once more as text, in the order asked. JavaScript puts ids that are whole numbers first, so the text
  read as a note. The answers now count as said again in any order, each as often as it was given.
  With more than six answers only the order of the record counts, because every order would be a try when answers begin with one
  another. An agent's own question has at most four.
- The bot chat builds its line from what the host tells the bot. It dropped the mark of a note, and cut an answer such as
  "- Mode: fast" down to "fast". The note now reads as in the thread.
- The question is left out only when there is one line with one colon. Several lines stay as they are, "Layout: Single line · Scope:
  Mobile too", because nothing says whether a line begins a question or belongs to the answer before it. Android does the same.
- What the bot is told does not name the kind of a request. When the opening line is not loaded, an agent's own approval or secret
  read "Question closed" too. It now reads "Request closed" (`botChat.requestClosed`, nine languages). A loaded question keeps
  "Question closed".
- When only the engine's copy of the message is loaded, it has no request id. A declined question read "Answered · decline" there.
  It now counts as not loaded.
- Without questions the host writes a note only for an agent. What a person typed there stays as it is.

## Limits

- "Dismissed" can still stand where nobody dismissed it, because the host sends "cancel" without a text there: when a newer
  question replaces an old one (restart_recovery_helpers.rs) and when a thread is marked done (resolve.rs). A text from the host
  would tell them apart. The Android app on goat2 shows such a text as the person's answer, so that waits for its fix.
- When neither the question nor how it ended is loaded, an answer that is exactly "decline" reads "Request closed".
- The log does not say who answered. Every other text beside an answer is shown as a note.
- JavaScript reads `7.0` as 7, and whole numbers above 2^53 lose digits.
- NOT RUN: a real host with a real agent, a real phone, the packaged app.
