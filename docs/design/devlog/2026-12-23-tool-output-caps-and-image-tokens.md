# Tool output head and tail caps, spill files and image token accounting

## Goal
An agent that runs a noisy command or asks for a large tool answer sees its start and its end, the counts of what was left out, and the path of a file that holds the rest. Automatic compaction before a turn counts pending images by their pixels and keeps room for the model's answer.

## Baseline & Audit Evidence
Baseline `9aa82b7676` (2026-12-23). All findings are from reading code at that commit.

| Path | Finding |
|---|---|
| `crates/goat2-host-ports/src/mcp/outbound.rs:31` | An MCP result over its cap (32 KiB, 8 KiB for Antigravity) becomes an envelope with a 1 KiB `preview` of the start. The end is lost and nothing is kept to read later. |
| `crates/goat2-host-ports/src/mcp/outbound.rs:145` | An error message over the cap keeps its first 256 bytes only, so the final failure line is lost. |
| `crates/goat2-engine-acp/src/client_terminals.rs:32` | ACP client terminals answer `terminal/output` with up to 4 MiB inline when the agent names no limit. |
| `crates/goat2-host-kit/src/process_bg.rs:339` | The completion wake of `process.run` cuts its excerpt to the first 4,000 characters, so a failing build's last lines are missing. |
| `crates/goat2-host-terminal/src/bg_process.rs:171` | `process.read` without `tailBytes` returns the last 16 KiB and drops the start and the omission marker. |
| `crates/goat2-engine-sdk/src/pi/pre_compaction.rs:138` | Compaction before a turn starts at 85% of the raw window. It reserves nothing for the answer, ignores the input about to be sent, and runs again on every turn when a compaction frees too little. |

No estimator in the Rust host, the engines or the TypeScript packages derives image tokens from base64 length. Context use comes from the counts each provider reports. The gap is the pending input, whose images no count covers until the provider answers.

Shells that an engine runs itself (Codex, Claude, OpenCode, Pi) are bounded by that engine and never pass through GOAT before the model reads them. They are out of reach here.

## Decisions
- One pure module, `goat2_engine_api::output_cap`, owns the cut and the spill file. `goat2_engine_api::image_tokens` owns the image estimate. Both sit in layer 0, below every consumer.
- Spill files live in `threads/<id>/scratch/tool-output/`, are written under the thread store's write gate, and never make a removed thread folder again. The conversation scan of storage cleanup already skips `scratch`. A soft-deleted thread's snapshot keeps them with the rest of the folder.
- Files are private to the user, at most 8 MiB each, and pruned to the newest 32 files and 32 MiB per thread.
- The host redacts before writing, with live approval values and provider secrets as well as the shared rules. A value under a key that names a token or session is replaced, so the file can differ from the answer there. The envelope says so.
- An MCP spill file holds indented JSON, then each long text of the answer verbatim under its JSON pointer, so an agent can search and slice it by line. A file with such texts or an untrusted frame ends in `.txt`, because it is not JSON alone.
- Outside clients and remote MCP callers get no file and no path.
- Two kinds of answer are never written: `memory.*` (a later forget has nothing extra to remove) and `secret.fetch` (a reply can hold a new secret no rule knows).
- `goat2` gained its own saving of long output while this branch was in review (`b8e256546a`). Joined: its envelope keys, its order (secrets go before the cut) and its rule that only a local agent in full access gets a path hold for every MCP answer. A terminal's file is that agent's own command output in its own thread folder, so it is named in every mode. The files of `b8e256546a`, which the host removes after a day, are for `screen.run` only. Every other answer goes to the thread's folder through the rules here.
- Screen and code cells of a thread share one process whose globals stay for later cells, and a code cell can read tabs, apps and phones through the `screen` global itself. A thread is marked before a screen cell runs, before a code cell runs whose code names `screen`, when a code cell makes a private call, replays one or loads a stored value, and when a screen call was recorded. None of a marked thread's code cell answers is written until the host restarts, which ends that process too. A code cell that made, replayed or loaded a private answer marks the thread for its screen cells as well, whose long texts then get no file either. The word `screen` in a text or comment marks the thread as well: that costs a file and leaks nothing.
- The client file reader of an ACP session serves its own thread's tool output folder, read only, and not when a symlink stands in its place.
- Output that counts as untrusted keeps its untrusted frame inside the file, and the envelope repeats the warning beside the path.
- A terminal gets one file, written once after its command exits. The note beside the path says when the middle was not kept or when reading stopped before the output ended. The counts include what was not kept.
- The MCP envelope keeps every existing key. New keys are `previewTail`, `omittedBytes`, `approxTokens` and `fullOutput` (`path`, `bytes`, `lines`). The hint says how to read the file.
- A caller's own bound wins. `outputByteLimit` and `tailBytes` keep their current meaning.
- `thread.turn_diff` keeps its clipped `diff` and names a file with the whole one.
- An error over the cap keeps the first 256 bytes of its message whole, where clone cleanup names a leftover folder, and gains the last 256.
- Windows of 32,000 tokens and more reserve room for the answer (at most an eighth of the window and 20,000 tokens) and a buffer (at most a twentieth and 13,000). Compaction starts at the lower of 85% and what is left. That is 82.5% for a 128,000 token window with a large answer, and still 85% from 200,000 tokens up. Smaller windows keep the plain 85%.
- Pending input counts once the history fills a quarter of the window, because compacting frees history only.
- After a compaction, the next one waits until use grew by a twentieth of the window. The wait ends early when the window changes, when the turn and its answer would no longer fit, or when the context shrank some other way. A window under 32,000 tokens keeps an eighth for the answer in that check.
- The timeline keeps the full retained terminal output. Only the answer to the agent is cut.

## Wiring
| Layer | Shell output | MCP output | Image and window budget |
|---|---|---|---|
| Pure logic | `output_cap::cut_middle` | `output_cap::cut_middle` | `image_tokens`, `TurnBudget`, `PreCompactionPolicy` |
| Storage | `output_cap::write_spill` in `Host::write_tool_output`, under the store's write gate | the same | none |
| Host and engine | `client_terminals/output`, `bg_process`, `RegistrySource::set_tool_output_sink` | `outbound`, `saved_output` | Pi `prompt_payload` and `maybe_run_pre_compaction` |
| Agent surface | `terminal/output`, `process.run`, `process.read`, completion wake | every `tools/call` answer in `server_handler` | the turn start of a Pi session |

## Invariants
- [x] No code path edits an earlier turn's messages, tool results or images.
- [x] A capped MCP answer is valid JSON within its cap, with status, error code, reason, cursors, handoff and cell abort data kept.
- [x] Write receipts and handoffs keep their present limits.
- [x] Exit codes and the last lines of output survive every cut.
- [x] Cuts fall on character boundaries.
- [x] A failed spill write never fails the call and never names a path.
- [x] Answers under the cap are byte for byte what they were.
- [x] This branch changes no file of the screen, computer use or screen cell crates.

## Active Branches/SHAs
| Branch | Scope | Baseline |
|---|---|---|
| `feat/compaction-tool-output-diet-2` | this entry | `9aa82b7676` |

## Verification Proofs
| Check | Result |
|---|---|
| `cargo fmt --check`, `pnpm check:ratchets`, `scripts/check-layers.py`, `scripts/check-discipline.ts` | clean |
| `cargo clippy --all-targets -- -D warnings` on the changed crates and `goat2-host` | clean |
| `output_cap`, `image_tokens` | Korean, CJK, emoji and newline cuts, exact saved bytes, private modes, symlink refusal, pruning. A 1280 by 720 image counts as patches, whatever its base64 length. |
| `goat2-host-mcp` | An over-cap answer names a file with the whole text. Outside clients, memory and secret replies get none, in fresh, resumed and later cells, and code cells that used the screen get none. |
| `client_terminals` | Counts add up with output that was not kept, at every offset around the tail. One file per command. |
| `bg_process` | The new long-output test fails on the baseline, which drops the start. |
| `pi::pre_compaction` | Thresholds, pending images, the wait after a weak compaction and when it ends. |

Independent review: the code passed at `55592831d3` with no P0 or P1. The merge of `goat2` had one P1, a code cell's memory text returned by a later screen cell into the landed files. It is fixed with a mark both save sites read.

Failures seen on this machine that are not from this change (base `bb37e4840f`):
- `force_stop_answers_when_the_engine_never_stops` fails in the full `goat2-host-mcp-dispatch` suite on the base too, and passes alone.
- Seven `mcp::stdio_pool` tests in `goat2-host-mcp` fail on the base too.
- Two `binary_identity` and two `install_recipes` tests in `goat2-host-engines` fail in full runs on the base too, not each time, and pass alone.
- `h28_dynamic_workflow_real_os_sandbox_toctou_and_1mib_cap` fails on the base too: the `python3` stub cannot load the developer tools inside the sandbox.
- `timeout_kills_grandchild_process_group` in `goat2-engine-acp` hung, as it did in a base run. The rest of that crate passes.
- `version_probe_bounds_stdout_stderr_and_kills_process_group_on_timeout` arms a 500 ms deadline before its child is up and fails under load. It passes alone. Not run on the base.
- `host_stall_monitor_wakes_idle_member_on_unanswered_instruction_and_caps_at_three` failed once in a full run and passes alone. Not run on the base.
- `direct_agy_usage_checks_the_winner_before_sending_usage` and `worktree_restore_brings_back_a_snapshotted_child_worktree_and_replays` failed once under load after the merge of `goat2` and pass alone, three times each. Not run on the base.

## Open Gaps
- NOT RUN: Windows builds, a live session with each provider, and the whole `goat2-host` suite at the final head. 18 of its test files around MCP, code cells, ACP, memory and secrets ran there.
- A completion wake with Korean and plain text mixed at its ends can show about 2,000 characters in place of 4,000. Its omitted count is right and `process.read` returns more.
- A code cell that reads a page through `screen` does not carry the untrusted frame in its inline answer. That was so before this change, and such an answer is never written to a file.
- The code cell journal keeps completed step results, replies of `secret.fetch` included. That was so before this change.
- `process.run` and `process.stop` now answer at most 16 KiB of start and end. The process log keeps the rest.
