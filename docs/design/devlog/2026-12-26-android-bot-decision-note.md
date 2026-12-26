# Android: the bot chat says how a question ended

Branch `fix/android-bot-decision-note` on top of `fix/android-item-ids-per-turn` (09ce399bb42), native Android only.

## Why

When a question ends, the computer writes a note for the agent (`crates/goat2-host-ports/src/bot/asks.rs`, `delivery_text`). The bot chat
showed that note as it was: "Decision answered: … Decision id: pending:… Answered by: the person", in English, with ids and with the value
of the option.

## What the chat shows now

| Case | With the card of the question | Without it, for example when it is on an older page |
|---|---|---|
| Answered with an option, own words or a form | The card alone | "Answered · <answer>" |
| Answered by an agent with a reason | The card, and "Answered · <label> · <reason>" | "Answered · <answer> · <reason>" |
| Closed without an answer | The card alone, with the word for how it was closed | "Question closed" |

- `GoatBotDecisionNotes` reads the note. With the question known it splits the answers by the words of the questions, and shows labels for values.
- The card and the note are compared. The note is left out only when the card shows the same answer.
- A copy of the note that a person sends stays as it is. Only messages of the computer are read as notes.
- An agent that chose an option gives a reason with it. The card showed the reason in place of the option. It shows the option now.
- The words are those of the web client, in all nine languages.

## Compared with the web and the iPhone app

- The web (`packages/goat2-client/src/botInputNotice.ts`) puts the answer into the line of the question. Android has a card there.
- The web cuts the answer at 96 characters and shows none that holds words such as "Decision id:". Android keeps what a person wrote whole.
  An agent's answer with such words shows only "Answered".
- The web shows the value of an option in this line. Android shows the label when it knows the question.
- The iPhone app leaves out every note. An agent's reason, and an answer whose question is not loaded, are then shown nowhere. It also decides by
  the text alone (`GoatBotPageProjection+Helpers.swift`), so by reading it hides such a text from a person too. Not changed here.
- The reason for a decision with options is not in the note of the computer, so neither the web nor Android shows it.

## How a question was closed

The card said "Withdrawn" for every question that nobody answered. `QuestionClosing` now keeps how it ended. The card in the bot chat and
the line in a thread show the same word, and TalkBack reads it.

| Outcome in the log | Word | Web, for a question |
|---|---|---|
| `expired` | Expired | Closed |
| `withdrawn` | Withdrawn | Closed |
| `cancel` without a text, `cancelled`, `dismissed` | Dismissed | Dismissed for `cancel` |
| `cancel` with a text of the computer, such as "the run ended" | Question closed | Dismissed |
| `decline` | Declined | Declined |
| Any other | Question closed | Closed |

- The web has "expired" and "withdrawn" for secrets and handoffs (`projectThread.ts`), and not for questions (`askAnswer.ts`).
- The computer closes a question with `cancel` too, when a run ends, an engine closes it or after a restart. It writes the reason as text. The
  person did not dismiss it then, so the card does not say so.
- A thread showed nothing for a question without an answer. It has a line now, for example "Expired · Which track?".
- A question with an outcome that the app did not know stayed open, with its buttons. It is closed now.
- The history of the Inbox takes its word from the computer, which calls a dismissed question withdrawn. Not changed here.

## The name of an answered question in a thread

"Answered questions" was English in every language. The row, its spoken name and the copied text now use the words of the web
(`workLabels.answeredQuestions`). `ThreadAnswerWireTest` checks all nine languages in the list of the thread and failed on Korean before.

## Settings

The filter button and its two submenu rows had English names for TalkBack in every language. The translations existed and were not used.

## Checks

- `BotDecisionNoteTest` has 17 cases with the texts of the computer, also "Answer: Canary" with "- note: …" from `fix/host-answer-without-questions`.
  Of the first 16, 15 failed before the change. The other one guards a person's own copy. The 17th, an expired question whose card is in the chat,
  came later and fails when the rule for closed questions is taken out. `SettingsScopeSpokenNameTest` failed before its change.
- Full Android unit suite on 72871a1e981: 6669 tests, 0 failures, 31 skipped. That is 5942 in `testPreviewDebugUnitTest` (30 skipped) and 727 in
  `testPreviewDebugComposeUnitTest` (1 skipped). What came later is not in that run. The 17th case was run with its class.
- For how a question was closed: 21 tests failed first, on the card and in the thread, while it is open and after it is opened again. 786 tests of the
  classes concerned were run. 783 passed together, and 3 of classes that need a JVM of their own passed alone. NOT RUN: the full suite and the emulator.
- `pnpm check:parity` and `pnpm check:ratchets` pass.
- Emulator with a scratch host, the same log before and after: an option with a value, and a withdrawn question, English light and Korean dark. With the
  new app also own words, a decision by option, and the name of the filter button in Korean.
- NOT RUN by hand: the line itself, an expired question, a form, and the answer of an agent. The line was rendered from the chat screen in a test.

## After the review (local, on top of the approval branch)

- When the computer says the note in another way, only the lines the app knows for certain are left out: the title, the ids and who answered.
  The rest stays, because it can be the answer.
- Without its card nobody knows which line of a form begins a question. One question with one colon is cut there, everything else is shown as
  it is, without the dash in front. The web leaves the questions out in that case.
- Words of an agent that look like a line of the note stay. Of a note inside an answer only the lines of the envelope go.
- Answers by name keep their names on the card when the computer sent no question.
- An older page that brings the card later takes the line away again (`BotDecisionNoteTest`).

## The context of a question

The question and what the agent explains are both shown in the thread, the bot chat and the Inbox, each once and in one text, so TalkBack reads
them once. A marked summary gives way to a context that begins with it, by the same rule as for approvals. A question that may still be cut says
"This text may be incomplete." in all nine languages and can be answered all the same. A single question without options no longer stands twice in
the bot chat.

Known: the reason an agent gives with the option of a decision is shown neither on the card nor in the thread. It was the same before.

21 of the new tests failed before the change. NOT RUN: the full suite and the emulator.
