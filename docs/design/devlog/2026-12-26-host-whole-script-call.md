# The whole text of a blocked script call and of computer use cards

Branch `fix/host-whole-script-call`, base `goat2` at `33c5219cd4`.

## Goal

A person never allows something whose text is not whole. Where a text has to be shortened, the card says so, and what
Approve covers is always on it.

## The faults

- A call that a `goat_run` script makes stops for a person. The card showed its arguments cut at 512 bytes, because the
  journal, the agent and the card shared one short text (`code_run.rs`, `goat_done.rs`).
- The host's computer use cards put the agent's purpose before the sentence that says what Approve covers, and then cut
  the whole at 4,000 characters without a mark. A long purpose pushed that sentence out. The two write gates and the card
  for deleting a project were built the same way.
- Secrets were looked for in the JSON text of the arguments. JSON escapes quotes and line breaks, so a registered value
  with a quote and an `Authorization:` line inside a string were not found.

## Decisions

- The card has a text of its own (`approval_args`), up to 16 KB. The journal and the agent keep 512 bytes, the call's row
  in the thread 160 characters.
- Why 16 KB: the card is one log line of at most 64 KB. The arguments are JSON inside JSON, where a quote or a backslash
  takes two bytes, so they take at most 32 KB. The rest is for the card's own words, which the line holds twice (up to
  24 KB in Korean), and the finished steps. Where all of it is at its largest, the store shortens the arguments first and
  keeps the card's words whole (`fit_blocked_args`).
- A cut text ends with `… (truncated)`, also when the store cuts it. The apps look for that mark.
- Secrets are removed from every string as it is, then from the whole JSON text, and only then is anything cut. The host's
  exact-value pass before the append covers the arguments too.
- The fingerprint was already made from the whole arguments. A test now holds that: two calls that differ only behind the
  cut are two calls, and an answer to one does not run the other.
- `words_before_tail` shortens the words before a sentence that must stay, with an ellipsis. Both computer use cards, both
  write gates and the project card use it. The result stays under 4,000 characters, because the web takes a context at
  that limit for one whose end is missing and then offers only Decline.
- Merged `goat2` at `1dd6c5b8b8`. The redaction before the append had moved to `goat2-host-ports`, and the step for the
  arguments moved with it.

## Open Gaps

- A computer use card inside a script says "this exact single call only", but Approve allows the app for the rest of the
  run. A second call with another purpose is granted without a card. The base does the same.
- Slack shows neither the arguments nor the name of a blocked script call, and Approve works there.
- Above 16 KB the text is marked and not whole. The person can still allow the call: the web's rule against approving a
  cut text does not cover the arguments of a script's call yet. The same holds for a write gate's shortened detail.

## Verification Proofs

- The new tests in `oversized_payloads`, `tool_output_seal_tests`, `extra_dispatch` and `code_mode` failed before the
  change: arguments ended at byte 512, a secret stayed in them, and the sentence about Approve was gone.
- The test that an answer runs only the call it was given for held before too, for the fingerprint. It is a guard.
- On macOS these fail here and on plain `goat2` at `1dd6c5b8b8`: `coordinate_tap_dwells_between_touch_begin_and_end...`,
  `responsive_capture_saves_png...`, `resolve_thread_upload_roots_allows...`, `startup_context_is_limited...`, and in whole runs
  `memory_v2_frozen_l1_per_turn_recall...`.
- `check:ratchets` is red on plain `goat2` at `1dd6c5b8b8` (`host-core-src-lines` 88070 of 88000). This branch adds no line there.
- NOT RUN: the apps, a real phone, Slack, Linux and Windows, the workspace.
