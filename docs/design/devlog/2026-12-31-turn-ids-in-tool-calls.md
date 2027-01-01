# IDs of turns in tool calls and stored messages

## Goal
IDs of turns are taken out of tool calls and stored messages. Only the top-level `goatTurn` argument of a call carries one.

## Decisions
- An ID is recognised by its form, so one of another host counts too. `[goatTurn]` stands in its place in
  answers, logs and errors. In arguments it is a short `turnref-` name made with a secret of this host. Other text and code stay as they are.
- Arguments: `Service::call`, which every tool call passes, those of code cells included. Results, errors and progress: where GOAT's
  own client tokens are taken out already.
- The caller reads a note when something was replaced. Calls inside `goat_run` code run as the thread of the call and need no ID.
- A file an agent attaches or uploads is refused when it holds an ID, because its bytes are not changed. A person may send any file.
- An app is refused when one of its files holds an ID this host knows: from a folder or GitHub, in an update, and in a file of
  `remix_local`. Text that only has the form of an ID may stay in an app.
- The digits of a turn that runs on this host are found in any spelling. Of an ID from another host the form is needed.
- `workspace.read` says in a note that `[goatTurn]` stands for text of the file. `workspace.write` refuses to save that in its place.
- The line in a message for Aside says where the ID belongs.

## Known limits
- After a restart, an old ID given without its prefix is not recognised, and a call repeated with a key made from it runs again.
- Only plain text is looked into. Compressed and UTF-16 files and encoded text are not.
- The bridge takes IDs out of what Aside's agent writes. The host does not look at that text again, as it arrives in small pieces.

## Verification
- `the_id_is_not_in_keys_or_approval_cards` and `code_run_records_inner_calls_emits_progress_and_redacts_secrets` cover it and fail without it.
- NOT RUN: a real Aside turn, Linux, Windows.
