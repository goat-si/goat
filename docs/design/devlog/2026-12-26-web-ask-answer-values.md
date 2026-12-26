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

## Limits

- The log does not say who answered. Every other text beside an answer is shown as a note.
- JavaScript reads `7.0` as 7, and whole numbers above 2^53 lose digits.
- NOT RUN: a real host with a real agent, a real phone, the packaged app.
