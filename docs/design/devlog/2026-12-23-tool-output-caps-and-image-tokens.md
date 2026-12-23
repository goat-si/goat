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
- MCP spill files hold indented JSON, so an agent can search and slice them by line.
- Outside clients and remote MCP callers get no file and no path. `memory.*` answers, and code cells that used memory, are never written, so a later forget has nothing extra to remove.
- Output that counts as untrusted keeps its untrusted frame inside the file, and the envelope repeats the warning beside the path.
- A terminal gets one file, written once after its command exits.
- The MCP envelope keeps every existing key. New keys are `previewTail`, `omittedBytes`, `approxTokens`, `outputPath` and `outputNote`.
- A caller's own bound wins. `outputByteLimit` and `tailBytes` keep their current meaning.
- The timeline keeps the full retained terminal output. Only the answer to the agent is cut.

## Wiring
| Layer | Shell output | MCP output | Image and window budget |
|---|---|---|---|
| Pure logic | `output_cap::cut_middle` | `output_cap::cut_middle` | `image_tokens`, `PreCompactionPolicy` |
| Storage | `output_cap::write_spill` under the store's write gate | the same | none |
| Host and engine | `client_terminals`, `bg_process` | `outbound` | Pi `prompt_payload` and `maybe_run_pre_compaction` |
| Agent surface | `terminal/output`, `process.run`, `process.read`, completion wake | every `tools/call` answer in `server_handler` | the turn start of a Pi session |

## Invariants
- [ ] No code path edits an earlier turn's messages, tool results or images.
- [ ] A capped MCP answer is valid JSON within its cap, with status, error code, reason, cursors, handoff and cell abort data kept.
- [ ] Write receipts and handoffs keep their present limits.
- [ ] Exit codes and the last lines of output survive every cut.
- [ ] Cuts fall on character boundaries.
- [ ] A failed spill write never fails the call and never names a path.
- [ ] Answers under the cap are byte for byte what they were.
- [ ] No file of the screen, computer use or screen cell crates changes.

## Active Branches/SHAs
| Branch | Scope | Baseline |
|---|---|---|
| `feat/compaction-tool-output-diet-2` | this entry | `9aa82b7676` |

## Verification Proofs
Pending.

## Open Gaps
Pending.
