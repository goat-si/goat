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
| P1-02.6 (:34) | #3822, #4040, #4041, #4045 ACP hardening | in progress | Fixed: edit alias precedence (#4041), oversized diff compaction (#4040/#4041). Handled already: mid-turn patch (`items.rs` `in_progress_content_diff_emits_inline_patch_mid_turn`), held prompts, Stop escalation, session/load quarantine. Open: #3822 background wake, handoff restart. |
| P1-02.7 (:35) | #3733 (14), #3736 (8) | in progress | Fixed: #3261 CODEX_HOME `..` after a symlink. Others under check. |

## Slices

| Slice | Commits | Red proof | Gate |
|---|---|---|---|
| ACP edit aliases (P1-02.6, #4041) | red ace943d35, fix e5fbc6f25 | red on lidge: items.rs:3749 shows `-short old / +short new` | fmt, clippy -D warnings, `cargo test -p goat2-engine-acp` green on lidge |
| Codex home `..` after symlink (P1-02.7, #3261) | red a4114dafb, fix bed627647 | pending | pending |
| Antigravity oversized diff compaction (P1-02.6, #4040/#4041) | red 593be5e54, fix 5f67fe874 | pending | pending |
| Declared tool schema enum guard (P1-02.5, #3773) | 0ba6d9f00 | guard (green by design) | pending |
