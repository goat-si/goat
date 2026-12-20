# Security: Enforce Rust GenUI Validator at Host Persistence and Streaming Boundaries (#6771)

## Goal
Fix P0 security issue `#6771` (`security(genui): host stores and streams fenced genui/interactive-card blocks without running Rust validator`) so that every fenced `genui` / `interactive-card` block (and raw HTML `<code class="language-genui|interactive-card">` equivalent) is validated fail-closed with `goat2_contracts::validate_genui_card` before host persistence, live streaming broadcast, snapshot/replay/page delivery, remote-thread relay, and HTTP bot reply extraction. Valid top-level cards pass byte-for-byte unchanged across web, desktop, mobile, and remote clients.

## 4-Layer Vertical Wiring
| Layer | Surface / Files | Wiring |
| --- | --- | --- |
| Core validator & streaming gate | [crates/goat2-host-kit/src/genui_sanitize/mod.rs](../../../crates/goat2-host-kit/src/genui_sanitize/mod.rs), [fence_parse.rs](../../../crates/goat2-host-kit/src/genui_sanitize/fence_parse.rs), [stream_gate.rs](../../../crates/goat2-host-kit/src/genui_sanitize/stream_gate.rs) | Pure fail-closed batch & streaming sanitizer (`parse_and_validate_genui_card`, `GenUiStreamGate`, `HtmlCodeFilter`, `RemoteTextAppendGate`, `sanitize_turn_item`, `sanitize_log_events`, `sanitize_wire_frame_value`, `sanitize_inherited_history`) backed by `goat2_contracts::validate_genui_card`. |
| Contracts & JSON parity | [crates/goat2-contracts/src/genui/validate.rs](../../../crates/goat2-contracts/src/genui/validate.rs) | Reused canonical Rust validator with 64 KiB cap, duplicate JSON key rejection (`UniqueJsonVisitor`), and TS-parity top-level `null` normalization for `initialState` / `bindings` / `intents`. |
| Host persistence & WS/HTTP boundaries | [crates/goat2-host-core/src/core/host_publish.rs](../../../crates/goat2-host-core/src/core/host_publish.rs), [mod.rs](../../../crates/goat2-host-core/src/core/mod.rs), [commands/turn_item.rs](../../../crates/goat2-host-core/src/core/commands/turn_item.rs), [actor/support.rs](../../../crates/goat2-host-core/src/core/actor/support.rs), [actor/engine_events.rs](../../../crates/goat2-host-core/src/core/actor/engine_events.rs), [actor/finish.rs](../../../crates/goat2-host-core/src/core/actor/finish.rs), [crates/goat2-host-ws/src/ws/streams.rs](../../../crates/goat2-host-ws/src/ws/streams.rs), [replay.rs](../../../crates/goat2-host-ws/src/ws/replay.rs), [fanout.rs](../../../crates/goat2-host-ws/src/ws/fanout.rs), [thread_feed.rs](../../../crates/goat2-host-ws/src/ws/thread_feed.rs), [remote_thread.rs](../../../crates/goat2-host-ws/src/ws/remote_thread.rs), [connection.rs](../../../crates/goat2-host-ws/src/ws/connection.rs), [bot_api_http.rs](../../../crates/goat2-host-ws/src/bot_api_http.rs) | Fail-closed sanitization on all `Host::append*` log/blob writes, `item_started`, `rebroadcast_code_run_progress`, `stream_text`/`stream_done`/`stream_clear`/`cut_off_item`, `last_answer`, `get_turn_item` (after `apply_subagent_detail`), WS `streams`, `replay`/`local_page`/`inherited_history`, `fanout`, `thread_feed`, `remote_thread`, `connection` (`GetTurnItem`), and `bot_api_http`. |
| Defaults, ratchets & proof tests | [crates/goat2-host-kit/src/genui_sanitize/tests.rs](../../../crates/goat2-host-kit/src/genui_sanitize/tests.rs), [crates/goat2-host-core/src/core/genui_validation_tests.rs](../../../crates/goat2-host-core/src/core/genui_validation_tests.rs), [crates/goat2-host-ws/src/ws/genui_validation_tests.rs](../../../crates/goat2-host-ws/src/ws/genui_validation_tests.rs) | Active by default with no opt-out flags; zero ratchet regressions (`host-core-src-lines` and `rust-file-lines-over-1000` preserved). |

## Baseline & Audit Evidence
- **Baseline commit**: `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d` (`origin/goat2`, 2026-12-20).
- **Pre-fix gap (inferred from code + observed via fail-first tests)**:
  - `goat2_contracts::validate_genui_card` existed in [crates/goat2-contracts/src/genui/validate.rs](../../../crates/goat2-contracts/src/genui/validate.rs), but no crate in `crates/goat2-host-*` invoked it.
  - All 3 fail-first security tests in [crates/goat2-host-core/src/core/genui_validation_tests.rs](../../../crates/goat2-host-core/src/core/genui_validation_tests.rs) failed on baseline before wiring: unvalidated `genui` / `interactive-card` blocks persisted directly into thread logs and blobs and leaked into live streaming snapshots.
- **Independent Neon Security Audit (observed across 3 rounds)**:
  - Round 1 identified 6 P0 parser/streaming desync vectors (outer-fence HTML/math/bare-CR desync, >64 KiB closing fence drain, entity whitespace in info strings, raw HTML `<code class="language-genui">`, >64 KiB opener padding) plus 4 P1 boundary gaps (`get_turn_item` ordering vs `apply_subagent_detail`, `inheritedHistory` in `sanitize_wire_frame_value`, `RemoteTextAppendGate` LRU eviction & `replace: true` reset, remote `Command::GetTurnItem`) and 2 P2 hardening items (`MAX_JSON_WALK_DEPTH = 128`, `TurnItemBody::Unknown`). All fixed.
  - Round 2 identified 2 additional P0 edge cases in `HtmlCodeFilter` (newline fence suppression during `OpenTag` and HTML5 zero-padded/semicolon-less numeric character references) and 1 P2 64 KiB container-prefix boundary split. All fixed.
  - Round 3 verified all fixes clean and signed off **APPROVED (`0 P0, 0 P1`)**.

## Decisions
1. **Place pure validator/sanitizer glue in `goat2-host-kit`**: `goat2-host-kit` is layer 1 and already depended on by `goat2-host-core` and `goat2-host-ws`, avoiding new crate dependencies and keeping `host-core-src-lines` (`91490 / 91495`) and `rust-file-lines-over-1000` (`134 / 134`) within ratchet ceilings.
2. **Eliminate `OuterFence` bypass state**: Instead of trusting an outer fence tracker that can desync with CommonMark HTML blocks (`<!--`, `<div>`), `remark-math` (`$$`), or bare `\r`, `GenUiStreamGate` validates any `genui`/`interactive-card` opener (top-level or container-prefixed) fail-closed and drains closing fences in O(1) memory (`ClosingFenceTracker`).
3. **Neutralize raw HTML `<code>` GenUI triggers at host boundary**: `HtmlCodeFilter` neutralizes raw HTML `<code class="language-genui|interactive-card">` (including HTML5 entity encodings) without suppressing line-start fence detection across newlines.
4. **Preserve TS validator parity on null optional fields while rejecting duplicate JSON keys**: `UniqueJsonVisitor` rejects duplicate keys fail-closed; top-level `null` on `initialState`, `bindings`, and `intents` is normalized to omitted so valid cards accepted by `@goat2/client` are not rejected.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `origin/goat2` | base | Pre-fix baseline | `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d` (2026-12-20) |
| `fix/security-genui-rust-validator-6771` | issue-6771 lane | Host fail-closed GenUI validation across persistence, streaming, replay, remote relay, and bot HTTP | Branch tip carrying this devlog commit (2026-12-20) |

## Verification Proofs
All commands below were observed passing (exit 0) on the final working tree prior to commit (ratchets and discipline re-verified on the committed `HEAD`):
- `cargo fmt --check` -> PASS (0 diffs).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked -p goat2-host-kit -p goat2-host-core -p goat2-host-ws --all-targets -- -D warnings` -> PASS (0 warnings, 0 errors).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-kit genui_sanitize` -> PASS (`12 passed; 0 failed`).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-core genui_validation_tests` -> PASS (`3 passed; 0 failed`; previously observed failing `3 failed` before fix).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-core command_tail_tests` -> PASS (`2 passed; 0 failed`).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-ws genui_validation` -> PASS (`2 passed; 0 failed`).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-ws bot_no_reply` -> PASS (`5 passed; 0 failed`).
- `pnpm check:ratchets` -> PASS (`host-core-src-lines: 91490 / 91495`, `rust-file-lines-over-1000: 134 / 134`, `crate-layer-violations: 0 / 0`, `rust-production-unwrap-expect: 1907 / 1943`).
- Independent Neon Security Review (3 rounds) -> **APPROVED (`0 P0, 0 P1`)**.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> run on committed `HEAD` before handoff.

NOT RUN:
- Full workspace / full-crate Rust test suites (`cargo test --workspace` and unfiltered `cargo test -p goat2-host-core` / `goat2-host-ws`) — deferred to GitHub PR CI per lane directive ("Focused Local Tests Only").
- TypeScript / web / mobile test suites (`pnpm test`, `vitest`) — no TS/web/mobile files modified.

## Open Gaps
1. **P2 (non-blocking defense-in-depth)**: Disallow `language-genui` / `language-interactive-card` classes on raw HTML `<code>` tags in `packages/shared/src/markdownPipeline.ts` as client-side belt-and-suspenders alongside the host `HtmlCodeFilter`.
2. **P2 (non-blocking schema tightening)**: Consider adding `#[serde(deny_unknown_fields)]` to `GenUiCardSpec`, `GenUiNode`, `GenUiIntent`, and `GenUiStateBinding` in [crates/goat2-contracts/src/genui/mod.rs](../../../crates/goat2-contracts/src/genui/mod.rs) after auditing client/contract compatibility.
