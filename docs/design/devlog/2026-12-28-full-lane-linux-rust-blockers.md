# Linux Rust failures of the full lane

## Goal

The Linux Rust jobs of `lane=full` pass again on the `goat2` tip, so the Nightly cut is not held up. No shipped code changes.

## Baseline & Audit Evidence

Base `0ead223485d6baf0cc7cac017f006053a16b7c20`, CI run 52257667981. Observed causes:

- `launch_placement`: the test registered the bare home folder as a project. Since `2961f79343e` (#7628) the host refuses that without
  an acknowledgement in `workspace-policy.json` (`crates/goat2-host-projects/src/projects/service/commit.rs:24`). Fails every time.
- `goat2-aside-acp` `commands.rs`: the fake CLI wrote the arguments and the line end in two writes. The bridge asks for the usage and
  the skills at the same time, so both could land on one line. Failed 7 of 60 runs on the base.
- `phone_android_bridge_tests.rs`: the fake phone sent no `pauseEpoch`. Since `8c64d76a99f` (#7618) the host refuses such a phone
  (`crates/goat2-host-device/src/device/android_bridge_session.rs:200`). The Android app sends it. Fails every time, so it was no race.
- `steer_and_archive::adopting_steer_refuses_when_settings_differ_from_previous_turn`: while `turn/start` is unanswered the engine
  holds the frames of its turn, and handles a usage update at once because it names no turn
  (`crates/goat2-engine-codex/src/engine/actor_control.rs:524`). The usage marker could come before the end of the turn, and the test
  then waited for it again. Failed 51 of 600 runs on the base, with the error of the CI run.
- `terminal::tui_tests::claude_tui_hands_off_a_private_instance_and_releases_it_on_exit`: the test named an MCP config file that does
  not exist. Since `cbe453e6f3` (#7620) the host reads that file itself and refuses the launch when it cannot
  (`crates/goat2-engine-claude/src/project_mcp.rs:573`). Fails every time.

## Decisions

- The checks of #7628 and #7618 stay as they are. The home folder is acknowledged by a host policy in the test's own data folder, and
  the test also checks that it is refused without one.
- The fake CLI writes one line per call. `local_models.rs` had the same script and got the same change.
- The codex test accepts the marker on either side of the turn's end. The order is no promise of the engine: a usage update belongs to
  the account, not to a turn.
- The terminal test passes its MCP config inline. Reading it from a file stays covered in the Claude crate
  (`crates/goat2-engine-claude/src/engine/account_files_tests.rs`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/ci-full-linux-rust-blockers` | Linux Rust lane | test fixes in five crates | `2aa55a2c49` for the first four (2026-12-28) |

## Verification Proofs

On `2aa55a2c49`, Linux x86_64:

- `cargo test -p goat2-aside-acp`: 80 passed. `cargo test -p goat2-engine-codex --test engine`: 201 passed.
- `cargo test -p goat2-host --test core_behaviour`: 403 passed. `cargo test -p goat2-host-ws --lib`: 825 passed, 1 ignored.
- Repeated runs without a failure: aside 300, phone bridge 100, codex steer 1000, `launch_placement` 20.
- `cargo clippy --all-targets -- -D warnings` on those four crates, `cargo fmt --all -- --check`, `pnpm check:ratchets` and
  `node scripts/check-discipline.ts`: clean.
- Independent review of `2aa55a2c49`: no P0 or P1 finding.

NOT RUN: macOS and Windows. The full lane runs on the merged commit.

## Open Gaps

- P2: without `HOME` the home folder checks of `launch_placement` are skipped, as before.
- P2: the marker check of the codex test accepts any usage event. Its transcript has only one.
