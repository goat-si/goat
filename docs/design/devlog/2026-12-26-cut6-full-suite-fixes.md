# Tests that failed on goat2 before Cut #6

Branch `fix/cut6-preflight`, base `goat2` at `f79941054ce`. Each failure below was reproduced on that base first.

## Decisions

- `artifact-shares` (#7352) is a folder every host start makes, so `uninstall/data.rs` lists it. Without it
  `--purge-data` refused a folder chosen with `--data-dir` as holding a person's files.
- `--short-lists` (#7356) is intended for engines that load every tool list at once (`lazy.rs` `defers_mcp_tools`).
  The session test now expects it.
- #7349 had dropped `path:string[]`, `state:object` and `debug:boolean` from the core `screen.run` guide to stay under
  2,400 B. They are back. `capabilities` and the second `warnings?` lost their types instead.
- The phone topic was 8,186 B with a cap of 7,500 B. Every method, option and tested refusal code stays. The longer
  explanations are in `references/phone.md`, which already had them.
- `ArtifactShareControl.tsx` drops `sm:max-w-lg`: Tailwind never generated it, and `DialogPopup` is `max-w-lg` already.
- `MoveToProjectRow.tsx` (#7366) used `mx-2.5`, also never generated. `px-2.5` is, and puts the error under the row's icon.
- The stand-in host of the Windows sandbox tests waits on its stdin. It used to start `ping -n 3600`, which outlived the
  kill of `cmd`.

## Proof

See the pull request for commands and results.
