# MCP `outputSchema` Strictness, Media-Only Turns, and Android Native Thread Feed R8 Keep Rules

Base: `64ab4253c` (`origin/goat2`), branch `feat/ade-mcp-output-schema-media-only-turn-r8-keep`.

## Summary

Delivers three disjoint backend and Android release-packaging upgrades under strict P->A->B->C->D discipline with zero Web/Desktop/iOS UI changes, zero new Cargo dependencies, and `crates/goat2-host/` unchanged (`+0L`):

1. **Built-in MCP Catalog `outputSchema` Strictness & Image Projection Conformance (`crates/goat2-host-mcp-catalog`)**:
   - Audited all 43 catalog tools declaring `outputSchema` across `host.json`, `memory.json`, `part5_ops.json`, `project.json`, `repo.json`, `schedule.json`, `terminal.json`, `workspace.json`, and `worktree.json`.
   - Closed every complete `properties`-bearing object schema (root, nested objects, array items, `$defs`) with `"additionalProperties": false`, while keeping intentionally property-less placeholder objects (`{"type": "object"}`) and explicitly documented partial/compacted R1-L2 projections (`host.status.hosts[]`, `project.read.$defs.ProjectIcon`, and `project.create`/`project.update` compacted subsets) open so real runtime responses validate cleanly within the 7,500 B `goat_describe` cap.
   - Synced missing optional/required runtime fields into `memory.status` (`MemoryStatusSnapshot`), `memory.forget` (`externalUntouched`), `schedule.create` / `schedule.update` (`TaskView`), `schedule.run` (`firingId`), `queue.promote_to_steer` (`queueRevision`), `worktree.list` (`primaryRemote`), and `host.status` (`notQueriedHosts`, `omittedMetrics`, `hostsCompact`, `notQueriedFrom`, `omittedHosts`, `omittedHostsNote`, plus `"not_queried"` reachability), tightened redundant wording on `schedule.create`/`schedule.update` to preserve describe-cap headroom, and replaced bare untyped `"value": {}` on `schedule.test_filter.filters[]` with an explicitly typed JSON-value union.
   - Added fail-first conformance tests in `crates/goat2-host-mcp-catalog/tests/output_schema_conformance.rs` verifying schema validity (`sanitize_mcp_schema`), `$ref` integrity, required-key coverage, strictness (including array-typed `["object", "null"]` property-less guards), zero unbounded raw base64/binary string leaks in declared `outputSchema`s, contract DTO key coverage (`MemoryForgetResult`, `VcsListRefsResult`), negative probe detection, and `sanitize_mcp_payload` top-level vs. nested image projection stripping.

2. **Media-Only Turns (Empty/Whitespace Prompt + Validated Attachments) (`crates/goat2-host-kit`, `crates/goat2-host-api`, `crates/goat2-host-ports`, `crates/goat2-host-core`, `crates/goat2-host-mcp-dispatch`, `crates/goat2-host-mcp-catalog`)**:
   - Added shared pure helpers in `crates/goat2-host-kit/src/media_turn.rs` (`has_turn_content`, `validate_turn_content`, `format_duration_compact`, `format_attachment_descriptor`, `format_media_turn_summary`, `effective_turn_summary`, `input_summary`, `first_line_or_media_title`) so `crates/goat2-host-core/src` stays strictly within `host-core-src-lines` (`91,493 / 91,495`).
   - Rejected turns where text is empty/whitespace AND attachments (and context records) are empty across `SendInput` (prior to `record_workspace` mutation), `prevalidate_user_send`, MCP `thread.send` (`precheck_thread_send`), and Pen 2 `handle_remote_send`, while cleanly admitting valid media-only turns across `SendInput`, `StartThread`, `RewindBranch`, and MCP `thread.send` (including omitted `text` via `#[serde(default, alias = "message")]` on `ThreadSendArgs` and `registry.json`).
   - Surfaced attachment metadata—including sniffed video `durationMs`, `width`, and `height` from PR #6871—across `StartThread` title seeding and worker `ChildStarted.task` (retaining host-sniffed draft metadata), `initial_title_request` / `spawn_initial_title` (never misclassified as trivial greetings), `title_messages` regeneration context, `RunDigestCapture::capture_input`, and `ChildStarted.task` in `accept.rs` / `thread_send.rs`.
   - Preserved pure `RewindBranch` (`new_text: Some("")` with no attachments/context) and aligned `rewind_input_text_with_context` for context-only rewinds.
   - Added focused unit and end-to-end tests in `crates/goat2-host-kit/src/media_turn.rs` and `crates/goat2-host-mcp-dispatch/src/core/media_only_turn_tests.rs`.

3. **Defensive Android R8/ProGuard Keep Rules for Native Thread Feed (`apps/mobile-android/app/proguard-rules.pro`)**:
   - Added targeted, documented `-keep` rules for native thread-feed bridge/registry/model types shared between `:goat-thread-feed-core` and `:goat-pen-core` (`FeedReducerBackend`, `FeedReducerRegistry`, `GoatThreadFeedCoreView`, `FeedModel`, `FeedRow`, `FeedAppliedDelta`, `FeedViewCommands`, and related bridge DTOs/sealed hierarchies).
   - Added defensive keep rules for `io.ratex.** { native <methods>; }` (RaTeX JNI math renderer in `FeedMath.kt`), `@android.webkit.JavascriptInterface` bridge classes/methods (`-keepattributes *Annotation*` + `-keepclasseswithmembers`), and reflective `Class.forName(...)` bridges (`si.goat.mobile.platform.NativeSuspension`, `NativeSuspension$Companion`, `expo.modules.goatterminal.GhosttyTerminalNativeBridge`).

## Independent Reviews

- **A-Gate (Pre-Build)**: Independent `Gemini Neon (High)` audit flagged 2 P0 and 6 P1 items (7,500 B describe cap on `project.update`/`schedule.create`, 7 partial/extra-field runtime DTOs, `StartThread` draft metadata & `title_set_before_first_message` alignment, `SendInput` `record_workspace` ordering, `RewindBranch` alignment, `accept.rs`/`host-core-src-lines` ratchet cliffs, RaTeX `io.ratex.**` package name, and `@JavascriptInterface` R8 directive syntax). All 8 findings were incorporated prior to implementation.
- **C-Gate (Post-Build)**: Round 1 independent `Gemini Neon (High)` audit verified Item 2, Item 3, describe caps, guardrails, and clean-room rules as PASS, and flagged 0 P0, 5 P1 (`queue.promote_to_steer` `queueRevision`, `schedule.run` `firingId`, `worktree.list` `primaryRemote`, `host.status` 6 optional budget/multi-host fields, `memory.forget` `externalUntouched`), and 2 P2 (`StartThread` worker `ChildStarted.task` media summary and `["object", "null"]` property-less guard + DTO key coverage). All 5 P1 and 2 P2 items were fixed and re-verified for Round 2.

## Verification

- `cargo fmt --check`: passed.
- `cargo clippy --locked -j 2 -p goat2-host-mcp-catalog -p goat2-host-kit -p goat2-host-api -p goat2-host-ports -p goat2-host-mcp-dispatch --all-targets -- -D warnings`: passed (0 warnings).
- `cargo clippy --locked -j 2 -p goat2-host-core --lib -- -D warnings`: passed (0 warnings; `goat2-host-core` `--all-targets` has a pre-existing `E0063` in untouched `crates/goat2-host-core/src/core/genui_validation_tests.rs:43`).
- `cargo test --locked -j 2 -p goat2-host-mcp-catalog`: 42 passed (36 lib + 4 `output_schema_conformance` + 2 `strict_schema_catalog`), 0 failed.
- `cargo test --locked -j 2 -p goat2-host-kit media_turn`: 3 passed, 0 failed.
- `cargo test --locked -j 2 -p goat2-host-kit title_prompt`: 5 passed, 0 failed.
- `cargo test --locked -j 2 -p goat2-host-ports branch`: 5 passed, 0 failed.
- `cargo test --locked -j 2 -p goat2-host-ports remote_dispatch`: 10 passed, 0 failed.
- `cargo test --locked -j 2 -p goat2-host-mcp schedule_test_filter`: 2 passed, 0 failed.
- `cargo test --locked -j 2 -p goat2-host-mcp-dispatch media_only_turn_tests`: 3 passed, 0 failed.
- `cargo test --locked -j 2 -p goat2-host-mcp-dispatch thread_send_validation_tests`: 1 passed, 0 failed.
- `pnpm check:ratchets`: passed (exit 0; `rust-file-lines-over-1000` 133/134, `goat2-host-src-lines` 14326/14339, `host-core-src-lines` 91493/91495; `mcp-catalog-codegen --check` in sync).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `apps/mobile-android/app/proguard-rules.pro` syntax & duplicate directive check: 41 unique directives, balanced braces.

NOT RUN: whole-workspace Rust tests, full-package sweeps, Android Gradle R8 release build, frontend `pnpm test` / typecheck, and remote CI workflows (per focused local verification scope).
