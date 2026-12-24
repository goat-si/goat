# Inline marks: Rust core

## Goal

An agent can say which words of an answer matter with `:mark[text]{rank=1 tone=good}`. A theme decides whether and how
that is painted. Where nothing paints it (Slack, Discord, Telegram, push, memory, card previews) the person sees the
words and never the syntax. Highlighting answers (#6319) is a pack a person installs. It is not part of any prompt.

Class C4 (message text leaves the machine, wire contract). Base: goat2 at 5e107bed94.

## Baseline & Audit Evidence

Inferred from reading code at 5e107bed94.

- goat2-client-core is layer 0 and goat2-host-kit is layer 1, so the phone core cannot use a parser that lives in
  goat2-host-kit.
- A bot's final answer is one user.notified line. The chat in GOAT draws it and every channel posts it, so it can only
  be stripped where it leaves (slack_attachments_extract.rs, collect_slack_scan_items).
- Slack's live answer is append-only (live_progress/slack_stream.rs). Text that was sent cannot be taken back.
- The card keeps a cut answer (goat2-thread-store fold/event.rs). A mark cut in half cannot be read by any client.
- `variants.light` and `variants.dark` of a theme are maps of color strings.

## Decisions

1. **One scanner, in goat2-contracts.** goat2_host_kit::inline_marks exports it for the host and
   goat2_client_core::inline_marks for phones. Grammar: crates/goat2-contracts/src/inline_marks/parse.rs.
2. **Shape of `marks`** (coordinator, 2026-12-24): shape, intensity, ranks and tones with one hex color each, and the
   same object inside a variant. A variant became EnvironmentThemeVariant, which still reads as its color map.
3. **A stored config that cannot be read is dropped, a new one is refused.** One unknown shape from a newer build must
   not make the settings file unreadable. appearance.theme_set answers with the error instead.
4. **Only rank 1 takes the theme's shape.** Ranks 2 and 3 are underlined, so nothing outshines the conclusion (#6319).
5. **A mark that is never closed is plain text** (coordinator). Its opener is removed and nothing is painted. The outer
   one of nested marks counts.
6. **The Slack stream compares before it appends.** When a later character changes text that was already sent, the
   stream stops and the outbox posts the whole answer, as it does for a missed delta.
7. **An approval card keeps its text as it is.** It shows a command, and a command must read as it will run.
8. **Losing words is worse than showing syntax.** Braces that hold prose stay in the text (review, round 1).
9. **Memory strips what an agent writes, not what a person wrote.** Answers, memory.remember, bot notes and agent page
   edits lose the syntax. An edit in Settings keeps it, and so does a page that already shows it.
10. **The pack is a folder** (packs/answer-highlights). Nothing in the app refers to it.

## Verification Proofs

See the pull request for the commands and results on its head. Shared cases:
crates/goat2-host-kit/tests/fixtures/inline_marks_vectors.json (80 texts, 9 palettes), read by goat2-host-kit and
goat2-client-core. The web and phone clients (#7254, #7252) test against the same 80 texts and 9 palettes.

Independent review of b82b82832f (Opus 5.6, high): 0 P0, 4 P1. The bot card and the settled Slack card still showed the
syntax, nested list markers took quadratic time, and memory edits by a person were changed. All four are fixed with a
test each. Round 2 on 236854b57c: 0 P0, 0 P1. Later commits were not
reviewed independently: deep fences after a paragraph, holding back a last word while streaming (both P2 of round 2), the
appearance.theme_set description and a stream guard test. There was no separate audit of the plan before the code. The review covered the design.

## Open Gaps

- An older GOAT cannot read a theme whose variant holds `marks`, because it expects only color strings there. It
  matters after a downgrade with such a theme active. The three looks of the pack keep `marks` outside the variants.
- While machines of one bot hub run different versions, a reply with marks waits until the machine that owns the
  channel is updated.
- The web app sends its saved marks to a host only when host_status.themeStudio is set. That flag also promises background
  images and theme conversion, which another lane builds, so this host does not set it. Until then marks saved in the web
  Theme Studio stay on that device. Marks set with appearance.theme_set work without it.
- Text an agent reads (goat wait, live voice context) keeps the marks.
- The pack has no install button. A person copies the folder.
- goat2-host-core is over its line limit on the base (88049 of 88000 at 6cf5b5f705). This work changes no file there.
