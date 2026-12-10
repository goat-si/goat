# Windows Codex and speech tests

## Goal and baseline

Fix native Windows test failures. Baseline `70046526bd4963f730b3769e18935b2ee42d4611` includes requested base `bba00f340e64a3df6f6c3089b3cd5b5d5b8151f1`.

## Evidence and decisions

On Windows, both `structured_compact_is_sent_as_a_normal_prompt_with_image_and_context` and `workspace_probe_reads_skills_without_a_prompt` failed on `HOME` unwrapping. Their tests now fall back to `USERPROFILE`; the targeted tests passed. The existing assertions are unchanged.

`cargo fmt -p goat2-engine-codex --check` passed; workspace `cargo fmt --check` failed with OS error 206. `cargo test -p goat2-engine-codex` failed in the unrelated `direct_goal_control_pause_and_clear_call_goal_rpcs_without_synthetic_assistant_turns` shutdown assertion after 141 engine tests passed.

`cargo clippy -p goat2-engine-codex --all-targets --no-deps -- -D warnings` passed. A second full Codex test run failed at the same shutdown assertion.

The speech helper parser uses `serde_json::from_slice` on newline-terminated frames, which accepts CRLF as JSON whitespace. The `python3` executable on this machine exits 9009; `py -3` is available. `cargo test -p goat2-host-speech --lib helper_` reproduced all four reported failures (0 passed, 4 failed); further speech verification with a working `python3` is needed.

NOT RUN: Full passing crate gates and speech fixes remain pending.
