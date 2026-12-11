# Prompt diet, `finalConfirm` toggle, and natural bot handoff UX

## Goal

1. Strip over-restrictive guardrail/warning walls from both GOAT Bot sessions/workers and normal threads (plus `<computer_use>` skill text) while preserving core security invariants: prompt-injection data boundaries, secret/credential protection, and strict `external_boundary` isolation on Slack/shared/third-party channels.
2. Add a simple boolean toggle `finalConfirm` (default `false` = OFF) per bot (`BotProfile.final_confirm`) and for normal threads (`HostSettings.final_confirm`) whose only behavioral difference between OFF and ON is appending a concise `<final_confirm>` prompt block.
3. Replace robotic worker-delegation jargon in GOAT Bot replies and 20s progress notices with natural, brief assistant phrasing, leaving background execution details in the sidebar.

## Baseline & Audit Evidence

- **Baseline**: `origin/goat2` @ `f06fd3072ba` (2026-12-11).
- **Observed on baseline**:
  - `crates/goat2-host-ports/src/bot/prompts.rs`: `PERSONAL_DATA_RULE` prohibited signed-in browser sessions, local CLIs/apps, and files on disk even for the owner's 1:1 personal assistant bot; `ASK_FIRST` was injected unconditionally for every bot session/worker.
  - `crates/goat2-host-core/src/core/instructions.rs`: `RULE_AUTHORITY` escalated push/deploy/send unconditionally, and `DEVELOPMENT` included a broad approval-wall bullet.
  - `crates/goat2-host-skills/src/skills/builtin.rs` and `crates/goat2-host-skills/src/skills/references/{apps.md,errors.md}`: framed OS stops with fear-priming `"Tier 1 Hard-Block (STOP, ask human)"` and `"confirm/plan guard"` language.
  - `crates/goat2-host-ports/src/bot/prompts.rs` (`SESSION_RULES`) and `crates/goat2-host-bot/src/bot/receipt_lang.rs`: allowed bots to announce internal plumbing ("spawning a worker", `[Thread: ...]`) and post duplicate acknowledgements.

## Decisions

- **Keep `finalConfirm` minimal and prompt-only (owner directive 2026-12-11)**:
  - Default `false` (OFF) on both `BotProfile` (`#[serde(default, skip_serializing_if = "is_false")]`) and `HostSettings` (`#[serde(default)]`).
  - Classified `finalConfirm` as `person`-only in `packages/contracts/src/agentSurface/settingsAccess.ts`, `crates/goat2-host-ports/src/control/settings.rs` (`PERSON_ONLY_KEYS`), and `crates/goat2-host-ports/src/mcp/control_extended.rs`.
  - When `finalConfirm == false` on owner `full-access` sessions/threads, `<final_confirm>` is omitted completely and concise follow-through guidance applies.
  - When `finalConfirm == true` (or `external_boundary == true` on Slack/shared/third-party channels), `<final_confirm>` is appended (and `external_boundary` always keeps strict `EXTERNAL_PERSONAL_DATA_RULE` without `FOLLOW_THROUGH_RULE`).
  - Direct bot sessions and direct bot workers get `<final_confirm>` via `crates/goat2-host-bot/src/bot/brief/build.rs` (deduplicated from `compose_session_instructions` in `crates/goat2-host-core/src/core/actor/permit.rs`), while nested bot sub-workers inherit `bot.final_confirm || external_boundary`.
  - Bot profile rotation checks `record.final_confirm != bot.final_confirm` (`crates/goat2-host-bot/src/bot/brief/build.rs`).
- **Natural-assistant bot UX & proactive context lookup (owner addenda 2026-12-11)**:
  - `CORE_SESSION_RULES` instructs bots to respond with one short natural line (e.g., `"Looking into that — I'll get right back to you."` / `"잠깐 확인해서 정리해 드릴게요."`), start background work, and end the turn silently without mentioning workers, worker threads, or internal `[Thread: ...]` links.
  - `CORE_SESSION_RULES` and `DEVELOPMENT` instruct bots and normal threads to proactively resolve brief references from memory (`memory.search`), notes, recent threads (`thread.search`/`thread.list`), PRs, git/release history, and workspace/docs within their permitted scope instead of giving lazy brush-offs or unsolicited `NOT RUN:` disclaimers on plain Q&A.
  - `crates/goat2-host-bot/src/bot/receipt_lang.rs` updates 20s progress notices across all 5 languages (En/Ko/Ja/Zh/Ru) to remove mechanical worker terminology.
- **Round 1 review fixes (2026-12-11)**:
  - Passed `is_external_boundary(host, &card.id)` through `apply_restricted_brief` and `restricted_worker_prefix` so local bots with shared memory disabled aren't forced into `external_boundary`, and deduplicated nested restricted bot workers in `crates/goat2-host-core/src/core/actor/permit.rs`.
  - Added explicit credential non-disclosure and untrusted-data boundary rules to `EXTERNAL_PERSONAL_DATA_RULE` while keeping the explicit credential-file read restriction (`passwords, the keychain, ~/.ssh or other credential files only when...`), matching both `OWNER_PERSONAL_DATA_RULE` and the original external boundary guard.
  - Restored calm explicit `confirm/plan guard` handling in `<computer_use>` L0 (`builtin.rs`), `errors.md`, `apps.md`, and `pi-goat-mcp-extension.ts`.
  - Merged latest `origin/goat2` (`552e2015e14`) cleanly before Round 2 review.
- **UI & i18n**:
  - Web: added neutral `Final confirmation before external actions` toggle (default OFF) to General Settings (`apps/web/src/GeneralSettingsScreen.tsx`, `apps/web/src/settings/settingsSearch.ts`) and Bot Settings (`apps/web/src/providers/BotSettings.tsx`).
  - Mobile: added per-bot `Final confirmation before external actions` toggle to Edit Bot (`apps/mobile/src/features/goat-bot/MobileBotProfileSheet.tsx`) and thread-default `FinalConfirmSettingsSection` (`apps/mobile/src/features/settings/components/FinalConfirmSettingsSection.tsx`) wired into `apps/mobile/src/features/settings/SettingsServerControlsRouteScreen.tsx` (kept under the 1000-line mobile file ratchet).
  - Updated all 9 locales in Web and Mobile i18n catalogs.

## Prompt Budget Impact (Observed)

- `minimal`: `983 B -> 882 B` (`-101 B`)
- `codex`: `5195 B -> 5111 B` (`-84 B`)
- `claude-code-mode`: `5477 B -> 5393 B` (`-84 B`)
- `antigravity`: `5409 B -> 5325 B` (`-84 B`)
- `bot`: `5041 B -> 4957 B` (`-84 B`)
- `computerUseCoreMax`: `764 B -> 713 B` (`-51 B`)
- `prompt-budget` ratchet total: `15109 B -> 14795 B` (`-314 B`, ceiling `15206 B`)
- `host-core-src-lines` ratchet: `119652 / 119680` (`-28` net lines under ceiling)

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_feat-prompt-diet-and-final-confirm-toggle` | lead thread | Prompt diet + `finalConfirm` toggle + natural bot handoff UX | pending commit (2026-12-11) |

## Verification Proofs

Observed before commit (re-verified after final edits):
- `cargo test -p goat2-contracts --test generated` -> PASS (6/6)
- `cargo test -p goat2-contracts --test roundtrip` -> PASS (45/45)
- `cargo test -p goat2-host-ports -p goat2-host-skills -p goat2-host-bot` -> PASS (169/169 in `goat2-host-bot`, all passed in `ports` & `skills`)
- `cargo test -p goat2-host-core --lib instructions` -> PASS (30/30)
- `cargo test -p goat2-host-core --lib bot::commands::tests` -> PASS (10/10)
- `cargo test -p goat2-host-core --lib update_settings_persists_and_broadcasts_final_confirm_default_false` -> PASS (1/1)
- `cargo test -p goat2-host-cli --lib cli::tests::config_keys` -> PASS (1/1)
- `cargo test -p goat2-host-mcp-dispatch --lib control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift` -> PASS (1/1)
- `cargo test -p goat2-host-mcp-dispatch --lib control::tests::agent_settings_boundary_rejects_all_nine_person_only_keys_without_echoing_secrets` -> PASS (1/1)
- `cargo check --tests -p goat2-host-ws -p goat2-parity -p goat2-host-cli -p goat2-host-mcp-dispatch` -> PASS
- `cargo clippy --all-targets -p goat2-contracts -p goat2-host-ports -p goat2-host-skills -p goat2-host-bot -p goat2-host-core -- -D warnings` -> PASS
- `cargo fmt --all --check` -> PASS
- `python3 scripts/check-layers.py --manifests` -> PASS (54 crates, 0 violations)
- `pnpm --filter @goat2/contracts test` -> PASS (150/150 files, 1087/1087 tests)
- `pnpm -r typecheck` -> PASS (all workspace packages)
- `pnpm check:ratchets` -> PASS
- `pnpm check:i18n` -> PASS (9292 keys, 0 missing)
- Web unit tests (`BotSettings.test.tsx` 37/37, `generalSettingsScreen.test.tsx` 12/12, `scopedHostSettings.test.ts` 2/2, `settingsSearch.test.ts` 8/8) & Playwright E2E (`apps/web/e2e/final-confirm-toggle.spec.ts` 2/2 light + dark screenshots) -> PASS
- Mobile unit tests (`MobileBotProfileSheet.test.tsx` 19/19, `catalogs.test.ts` 8/8) & Release Hermes iOS Simulator paired E2E (`scripts/mobile-paired-e2e.ts` + Phone Use on `Agent behavior` screen showing `Final confirmation before external actions` OFF by default, past splash with 0 JS errors) -> PASS

NOT RUN:
- Repo-wide `cargo test --workspace` (per local verification scope; targeted crate suites and compile checks ran instead; full CI covers cross-platform workspace checks)
- Android emulator build/E2E (verified on iOS Simulator Release Hermes + unit tests)
- `crates/goat2-host` full integration test execution (updated test literals and `48 -> 49` assertions; fast Rust CI verifies integration test compilation/execution)

## Open Gaps

- Independent Terra review (`role: "review"`) pending after local commit.
- Push, open Ready PR targeting `goat2`, upload Web (light+dark) and iOS Simulator evidence screenshots from final head, link PR, and report.
