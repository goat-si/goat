# Aside Skills Parity, Agent Plugin Scoping & Merged Built-in Discovery

## Goal

Bring Aside's skill handling in GOAT 2 to parity with Claude/Codex native skill drivers:

1. **Zero double-injection for Aside-native skills:** GOAT skips `<goat_skill>` body stuffing when a turn invokes an Aside-native skill advertised by `aside-acp`, while continuing to inject non-Aside skills (Workspace, GOAT, Codex, Claude, Antigravity) normally. Aside's advertised skills also take precedence on the Aside provider row.
2. **Agent-scoped skills (`$<agent>:<skill>`) and account defaulting:** `~/.aside/u/<id>/agents/<slug>/skills/` roots carry `plugin_name = Some(slug)` so agent-scoped skills disambiguate cleanly as `$<agent>:<skill>` under canonical symlink confinement and frontmatter filtering (`disabled`, `siteSpecific`, `hidden`, `internal`, `metadata.*`). Account ID defaults to `0` when `~/.aside/accounts.json` is absent or omits `currentAccountId`, and honors configured `asideAccount` (`provider-instances.json` / `ASIDE_ACCOUNT`) with fail-closed validation.
3. **Full visible built-in discovery:** `aside-acp` merges `aside skills list --json` with bounded, read-only, symlink-confined frontmatter headers from `~/.aside/u/<id>/skills/builtin/` (local CLI mode only, never resurrecting CLI-disabled skills, never leaking into non-Aside drivers or Remote Control API token / remote host sessions).

## Baseline & Audit Evidence

- **Baseline commit:** `8d6554eaa5` (`origin/goat2`, 2026-12-28)
- **Pre-build audit (observed by reading code):**
  - `crates/goat2-engine-acp/src/engine/session_engine.rs` and `crates/goat2-engine-acp/src/engine/signin.rs` inherited `EngineSession::native_skill_snapshot()` default (`Ok(None)`), so `crates/goat2-host-core/src/core/actor/started.rs:988` received no Aside native skill inventory and double-injected `<goat_skill>` bodies for Aside-native skills.
  - `crates/goat2-host-engines/src/providers/host_skills.rs:130` defined `NATIVE_SKILL_DRIVERS = &["claudeAgent", "codex"]` (omitting `"aside"`).
  - `crates/goat2-host-skills/src/skills/aside.rs:14-50` left `plugin_name` unset for `agents/<slug>/skills/` roots (dropping colliding agent-scoped skills on `(source, harness, None, slug)`), returned `None` when `accounts.json` was missing or omitted `currentAccountId`, and ignored configured `asideAccount`.
  - `crates/goat2-aside-acp/src/commands.rs:82-93` treated `builtin_headers` as a fallback only when `cli::list_skills` returned empty/error, omitting visible built-in skills outside the CLI subset.
- **Adversarial read-only code audit on initial commit `08c1523e84` (observed):**
  - Identified 4 P1 issues and 2 P2 issues, all fixed in `9ee8ede0ca`:
    1. Inline YAML `metadata: { hidden: true } # comment` and quoted top-level frontmatter keys in `crates/goat2-aside-acp/src/commands.rs` failed open -> fixed comment stripping before brace trimming and key unquoting.
    2. `builtin_headers` previously merged local disk builtins in Remote Control `api_token` mode and read `config.account` instead of `config.account_selector()` -> gated on `config.on_this_machine() && config.active_token().is_none()` and `config.account_selector()`.
    3. `aside::configured_account` previously collapsed unreadable/malformed `provider-instances.json` and non-string `asideAccount` to `None`, allowed secondary Aside instances to hijack default `"aside"`, and ignored `secretConfig: ["apiToken"]` -> introduced 3-state `ConfiguredAccount::{Unset, Selected, Invalid}` selecting the canonical enabled Aside instance first and failing closed on malformed/non-string inputs.
    4. Mixed-case Aside skill names (`$Deep-Research`) missed exact-string matching in `started.rs:1103` when invoked lowercase (`$deep-research`), and `GOAT:` prefix filtering was case-sensitive -> emitted both exact and ASCII-lowercased spellings in `AcpSession::native_skill_snapshot()`, filtered `goat:` case-insensitively, and increased the bounded initial advertisement wait from 2 s to 4 s (within `NATIVE_SKILL_DISCOVERY_DEADLINE` = 5 s).
    5. Intra-`aside_home` symlinks (`u/3 -> u/2`) could cross account boundaries in `aside.rs` -> enforced `confined_account_dir` non-symlink component checks and exact canonical equality against `<real_home>/u/<id>`.

## Decisions

- **Zero changes to `crates/goat2-host-core/src`:** Kept net lines, fields, locks, and dependencies in `goat2-host-core/src` at `0` (all ratchets at 100% cap). All changes stay strictly within `goat2-host-skills`, `goat2-aside-acp`, `goat2-engine-acp`, and `goat2-host-engines`, and 100% disjoint from Lane A1 files (`crates/goat2-aside-acp/src/{server,turn,remote_stream,cli,catalog}.rs` and `crates/goat2-engine-acp/src/agents/aside.rs`).
- **Location of `NATIVE_SKILL_DRIVERS` and `EngineSession for AcpSession`:** In `origin/goat2`, `NATIVE_SKILL_DRIVERS` resides in `crates/goat2-host-engines/src/providers/host_skills.rs` (not `refresh.rs`), and `impl EngineSession for AcpSession` resides in `crates/goat2-engine-acp/src/engine/session_engine.rs` (delegating to `AcpSession::native_skill_snapshot` in `session.rs`, with `SigninPending` forwarding in `signin.rs`).
- **Bundle handoff:** Worker thread is depth-1 (cannot invoke GOAT `task.create` for external cross-model review) and remote `git push` returns HTTP 403 on this VM, so verified changes are delivered via a git bundle for coordinator push, cross-model Opus 5.6 + Aside review, and PR creation.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-skills-parity-and-scoping` | Track A Wave 2 worker | `goat2-host-skills`, `goat2-aside-acp`, `goat2-engine-acp`, `goat2-host-engines`, devlog | `9ee8ede0ca` (code, 2026-12-28) + devlog commit |

## Verification Proofs

- **Red-first proofs on `8d6554eaa5` (observed before implementation):**
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-skills -- aside_agent_scoped_skills aside_defaults_account` -> 2 failed (`aside_defaults_account_to_zero_when_omitted_and_honors_configured_aside_account`, `aside_agent_scoped_skills_disambiguate_and_filter_hidden_frontmatter`).
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-aside-acp --test commands cli_skills_merge` -> 1 failed (`$spreadsheet` missing).
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-acp aside_native_skill_snapshot` -> 1 failed (`native_skill_snapshot` returned `None`).
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines claude_and_codex_rows_let_their_own_skill_win` -> 1 failed (`row_skills("aside", ...)` let host win over own).
- **Green proofs on `9ee8ede0ca` (observed now, zero failures):**
  - `cargo fmt --all -- --check` -> exit 0.
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-skills -p goat2-aside-acp -p goat2-engine-acp -p goat2-host-engines` -> exit 0 (`goat2-host-skills`: 172 passed, 0 failed, 1 ignored; `goat2-aside-acp`: 35 lib + 8 `tests/commands.rs` + all integration suites passed, 0 failed; `goat2-engine-acp`: 944 lib + all integration suites passed, 0 failed; `goat2-host-engines`: 499 lib + all integration suites passed, 0 failed).
  - `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-skills -p goat2-aside-acp -- -D warnings` -> exit 0, 0 warnings.
  - `.dSYM` bundle count under `target/` -> `0`.
  - `git diff --stat origin/goat2 -- crates/goat2-host-core/src` -> empty (0 net lines/fields/locks/deps).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)` (re-verified on final head commit).
- `NOT RUN: cross-model Opus 5.6 task.create review (blocked by depth-1 worker limit; handed off to coordinator via git bundle), git push / gh pr create (HTTP 403 on VM; handed off to coordinator via git bundle), full workspace cargo test / macOS & Windows builds (covered by GitHub CI on PR).`

## Open Gaps

1. **P2 follow-up (deferred due to `goat2-host-core/src` ratchet freeze):** In `crates/goat2-host-core/src/core/actor/started.rs:1103`, `native_names.iter().any(|native| native == name)` is exact-case. `AcpSession::native_skill_snapshot()` emits both exact and lowercased spellings so mixed-case advertised skills match lowercase mentions, while a lowercase advertised skill invoked in mixed case (`$Deep-Research`) would need `eq_ignore_ascii_case` once `goat2-host-core` budget opens.
2. **Coordinator delivery:** Push branch from bundle, run cross-model Opus 5.6 + Aside review, and open PR against `goat2`.
