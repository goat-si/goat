# Tests that failed on goat2 before Cut #6

Branch `fix/cut6-preflight`, base `goat2` at `f79941054ce`. Each failure below was reproduced on that base first.

## Decisions

- `artifact-shares` (#7352) is made when a host opens its artifact links, so `uninstall/data.rs` lists it. Without it
  `--purge-data` refused a folder chosen with `--data-dir` as holding a person's files. `artifact-ai`, made by the first
  AI consent or pause, had the same gap. The purge test now makes that folder too.
- `--short-lists` (#7356) is intended for engines that load every tool list at once (`lazy.rs` `defers_mcp_tools`).
  The session test now expects it.
- #7349 had dropped `path:string[]`, `state:object` and `debug:boolean` from the core `screen.run` guide to stay under
  2,400 B. They are back. `capabilities` and the second `warnings?` lost their types instead.
- The phone topic was 8,186 B with a cap of 7,500 B. Every method, option and tested refusal code stays. The longer
  explanations are in `references/phone.md`, which already had them.
- `ArtifactShareControl.tsx` drops `sm:max-w-lg`: Tailwind never generated it, and `DialogPopup` is `max-w-lg` already.
- `MoveToProjectRow.tsx` (#7366) used `mx-2.5`, also never generated. `px-2.5` is, and puts the error under the row's icon.
- The stand-in host of the Windows sandbox tests waits on its stdin. It used to start `ping -n 3600`, which outlived the
  kill of `cmd`: one `ping.exe` stayed per test. The tests passed anyway.

## Proof

Each test below failed on the base with the fault above and passes on the branch, except the Windows ones.

- `cargo test -p goat2-host --test uninstall_keepalive`: named `artifact-shares`, then `artifact-ai`, before the fix.
- `cargo test -p goat2-host-core --lib external_mcp`: `perf_r5_stdio_server_reaches_the_engine_through_the_lazy_proxy_by_default`.
- `cargo test -p goat2-host-mcp --lib`: `tier1_describe_output_schema_opt_in_and_screen_topics_work` and
  `goat_screen_run_metadata_and_screen_target_api_parity`.
- `cargo test -p goat2-host-skills phone_`: the phone topic still names every method and option of `prelude.js`.
- `node apps/web/scripts/check-web-flat.mjs`: named both web files before the fix.
- Windows: `cargo test -p goat2-host-screen --lib win_sandbox` on a real machine, with `ping.exe` counted before and after.
- NOT RUN: the full suite (`lane=full`).
