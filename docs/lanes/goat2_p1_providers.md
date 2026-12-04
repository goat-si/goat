# Lane goat2_p1_providers: PRD catchup P1-02.1 .. P1-02.7

Rows `docs/prd/catchup/P1.md:29` through `:35`. Each row is a GOAT 1 issue checked on GOAT 2: a defect is
proven with a failing test first, or recorded N/A with file:line evidence. Builds and tests of this lane run on
lidge (cc-09 had 39 GB free, `scripts/disk-preflight.sh` refused).

| Row | GOAT 1 | Verdict | Evidence / slice |
|---|---|---|---|
| P1-02.1 (:29) | #2826 compaction tool names | N/A | GOAT 2 never builds the compaction request: `crates/goat2-engine-codex/src/engine.rs:2497-2511` sends `thread/compact/start` with only the thread id, and Codex serializes its own history. Every name GOAT declares to Codex fits OpenAI's `^[a-zA-Z0-9_-]{1,64}$`: servers `goat`, `goat-direct` (`protocol/client.rs:322-335`), tools `goat_describe`, `goat_call`, `goat_screen_run`, `goat_run` (`goat2-host-mcp-catalog/src/registry.json`, listing core/screen/code_mode); the longest composed name is under 64. The v1 issue never found the rejected name and was closed as consolidation. |
| P1-02.2 (:30) | #3348 native fork fallback | N/A | No production engine implements native fork: `EngineFactory::fork` defaults to Unsupported (`crates/goat2-engine-api/src/lib.rs:795-800`), only the fake overrides it (`goat2-host-engines/src/engine/fake.rs:995-1003`). Unsupported becomes the portable history fork (`goat2-host-ports/src/core/fork/source.rs:40-55`, tests `source_tests.rs:116-147`), so no fork depends on a source session that can vanish. |
| P1-02.3 (:31) | #3445 update gate through afterUpdate | N/A | GOAT 2 has no provider update: `EngineFactory::install_start` defaults to Unsupported (`goat2-engine-api/src/lib.rs:981-988`) and no real driver (codex, claude, acp, engine-sdk helper/pi) overrides it, only the fake (`engine/fake.rs:1148`); there is no afterUpdate hook or service restart anywhere (`rg -i afterUpdate crates apps/engine-helper`). ACP registry agents install into versioned folders under a file lock at launch (`goat2-engine-acp/src/registry/install.rs:1131-1190`), never replacing a running binary. |
| P1-02.4 (:32) | #3608 text-generation fallback eligibility | N/A | The host has no fallback to pick wrongly: title generation (the only host text generation, `goat2-host-core/src/thread_actions/title.rs:436-446`) uses the saved `text_generation_model_selection` instance through `factory_for_start` (`goat2-host-engines/src/providers/mod.rs:697-717`, refuses unknown and turned-off instances) and fails otherwise. The web keeps v1's full predicate (`apps/web/src/v1/packages/shared/src/serverSettingsTextGeneration.ts:287-343`). Gap noted for the coordinator: GOAT 2 has no automatic fallback at all. |
| P1-02.5 (:33) | #3773 empty `enum` in tool schemas | N/A + guard | GOAT 2 declares only four MCP tools (`goat2-host-mcp/src/mcp/mod.rs:3222-3249`, `:3319-3379`); their schemas have no bad enum. Guard test `declared_tool_schemas_have_only_nonempty_string_enums` (`goat2-host-mcp/src/mcp/tests/registry_contract.rs`). |
| P1-02.6 (:34) | #3822, #4040, #4041, #4045 ACP hardening | DEFECTS FIXED | Fixed red-first: #3822 (an Antigravity `end_turn` while a native background command runs ended the run; `deferred_work` ignored `background_command_tasks` and the flavor had no background hooks, `goat2-engine-acp/src/engine.rs`), #4041 edit alias precedence (`items.rs` read `Target` before `TargetContent`, no lower/snake aliases), #4040/#4041 oversized diff compaction (`antigravity_protocol.rs` cut full-file diffs to their 8,000 character tail, so large files had no inline diff). Already handled: mid-turn patch (`items.rs` test `in_progress_content_diff_emits_inline_patch_mid_turn`), held prompts (`agents/antigravity.rs:742-749`, `tests/antigravity.rs` `transcript_fast_done_settles_open_prompt_and_emits_token_usage`), Stop escalation (`engine.rs` cancel grace then process-group teardown, `tests/engine.rs:761-791`), session/load quarantine (`engine.rs:960-970`, `tests/antigravity.rs` `antigravity_session_load_replay_never_leaks_into_live_turn`, `saved_session_is_resumed_not_loaded`), handoff restart (GOAT 2 switches provider by stopping the old session itself: `goat2-host-core/src/core/actor.rs:4393-4447`, `:4579-4581`). Fix forward (review R1 P2): post-settle continuation for a task report that arrives after the run already ended (v1 `enablePostSettleContinuation`, `AntigravityAdapterV2.ts:258-262`) is not ported yet. |
| P1-02.7 (:35) | #3733 (14), #3736 (8) | DEFECTS FIXED, rest per item below | Fixed red-first: #3261 (CODEX_HOME `..` after a symlink resolved lexically, `goat2-engine-codex/src/home_layout.rs`), #3589 (Cursor shell output past the 64 MiB read bound copied all 64 MiB per chunk, about 25 ms a 4 KiB chunk, `apps/engine-helper/src/engines/cursor/projection.ts`). Items below. |

## Slices

| Slice | Commits | Red proof | Gate |
|---|---|---|---|
| ACP edit aliases (P1-02.6, #4041) | red ace943d35, fix e5fbc6f25 | red on lidge: items.rs:3749 shows `-short old / +short new` | fmt, clippy -D warnings, `cargo test -p goat2-engine-acp` green on lidge |
| Codex home `..` after symlink (P1-02.7, #3261) | red a4114dafb, fix bed627647 | red on lidge: `x/account` vs `y/account` | clippy, `cargo test -p goat2-engine-codex` green on lidge; fmt fixed in a82bb00bd |
| Antigravity oversized diff compaction (P1-02.6, #4040/#4041) | red 593be5e54, fix 5f67fe874 | pending | pending |
| Declared tool schema enum guard (P1-02.5, #3773) | 0ba6d9f00 | guard (green by design) | pending |
| Antigravity background commands (P1-02.6, #3822) | red 23c20d198, fix e10b8975b | pending | pending |
| Cursor shell output copy (P1-02.7, #3589) | red 073b12b15, fix b993f7ac3 | red locally: 200 chunks took 5094 ms | `node --test test/cursor-projection.test.ts` 6/6 locally |

## P1-02.7 items

| Item | Verdict | Evidence |
|---|---|---|
| #3261 lexical CODEX_HOME | FIXED | red a4114dafb, fix bed627647 |
| #3589 Cursor heavy output | FIXED (copy hot spot) | red 073b12b15 (5.1 s for 200 chunks past the bound), fix b993f7ac3 (0.1 s). The per-chunk `content_delta` events and the helper's unbounded reader channel (`goat2-engine-sdk/src/helper.rs:496`) are unchanged: the host drains them as they come. |
| #3588 Pi start ack | ALREADY HANDLED | `goat2-engine-sdk/src/pi/session.rs:445-469`: every start waits at most 30 s (`:30`, extended only while Pi has a dialog open), then ends the session with "Pi did not acknowledge the prompt; delivery is unknown". |
| #3385 Cursor session env | ALREADY HANDLED | `apps/engine-helper/src/engines/cursor/index.ts:82-95` applies the launch env; one helper per session (`goat2-engine-sdk/src/helper.rs:461`). |
| #3298 boot status cache | ALREADY HANDLED | `goat2-host-engines/src/providers/mod.rs:2-9`, `:410`: first rows are probed, never a stale cache. |
| #3412 Claude late steer badge | N/A | `goat2-engine-claude/src/engine.rs:1785-1793` ends the steer on completion; host has no pending steer badge state (`goat2-host-core/src/core/actor.rs:6933-6952`). |
| #3285 literal ~ in GROK_HOME | N/A | The v1 defect was three readers disagreeing (v1 usage expanded `~`, account and session kept it). GOAT 2 has one reading, the literal value, everywhere: account/usage `goat2-engine-acp/src/usage_grok.rs:94-96`, plan paths `agents/grok_plan.rs:48`, and the session inherits the variable unchanged; Grok Build documents `GROK_HOME` as an absolute path and does not expand `~` itself. |
| #3220, #3230, #3239, #1765, #3272, #3336, #3567, #3710, #3300, #3301 | NOT PROVEN | Read-only audits found no defect path; no failing test could be written from the code. |
| #3112, #1233, #3687, #3705, #3706 | NOT PROVEN (host half) | Mostly web/mobile composer flows (outside this lane); no host defect path found. |
