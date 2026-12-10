# 2026-12-11 — Antigravity Account Switch & `agy` CLI Login Sync (P0)

- **Base**: `72080ffc2cd9316db432f4dcfe17b832e9c1c11e` (`origin/goat2`)
- **Work class**: C4 (authentication, credential storage, live session lifecycle, provider settings)

## Problem & Root Cause

1. **Stale live `agy acp` processes outliving account switches**:
   - `Providers::auth_start`, `auth_respond`, and `watch_auth` (`crates/goat2-host-engines/src/providers/auth.rs`) never stopped warm/active engine sessions on `ProviderAuthPhase::Succeeded` or prior to OAuth code exchange, and `Command::SetProviderInstance` (`crates/goat2-host-core/src/core/commands/execute_6_7.rs`) did not recycle sessions when Antigravity auth config changed.
   - `Antigravity` (`crates/goat2-engine-acp/src/agents/antigravity.rs`) did not implement `AcpFlavor::session_program_status_check`, so idle sessions never transitioned to `ProgramStatus::Stale` on account or auth-config changes.
   - Consequently, after switching Antigravity accounts in GOAT, fresh `agy usage --json` probes and brand-new threads authenticated as the new account, while pre-existing `agy acp` child processes remained pinned in memory to the previous account's OAuth token (hitting the previous account's `HTTP 429 ResourceExhausted` quota and risking overwriting the newly stored token on hourly OAuth refresh).
2. **Default instance unconditionally isolated from system `agy` CLI login**:
   - `antigravity_environment` (`crates/goat2-engine-acp/src/agents/antigravity_auth.rs`) unconditionally set `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, `AGY_ACP_FORCE_FILE_STORAGE=1`, and `SSH_CONNECTION` even on the default `"antigravity"` instance.
   - Note on upstream architecture: the Antigravity desktop app uses a separate standalone credential store from the `agy` CLI (and `agy acp` rejects desktop-app sessions with `-32002`). GOAT can cleanly share and sync with the user's system `agy` CLI login (OS keyring or `~/.gemini/antigravity-cli/antigravity-oauth-token`), while added instances, non-Google auth modes (`gemini-api-key`, `agent-platform`), and managed harness runtimes remain isolated.
3. **Missing account identity detection, incomplete sign-out, and sticky non-Google override cache**:
   - `probe_antigravity` did not query `agy login --status`, leaving `auth.email` unset and making external `agy login` / `agy logout` switches invisible.
   - `antigravity_sign_in::logout` did not run the official `agy logout` subcommand in `SystemCli` mode to clear OS keyring / system CLI credentials.
   - `AntigravityProfile::prepare` did not clear sticky `cache/acp-auth-state.json` overrides (`gemini-api-key` / `agent-platform`) in GOAT's profile when returning to Google OAuth.

## 4-Layer Wiring Summary

1. **Core (`crates/goat2-engine-acp`)**:
   - Added `AntigravityCredentialStorage` (`SystemCli` vs `IsolatedProfile`), `AntigravityAuthConfig::effective_storage`, `cli_scope_args`, `clear_stale_override_auth_state` (GOAT profile only, never mutating external `~/.gemini/antigravity-cli`), `sync_system_login_file_into_profile` (`O_NOFOLLOW | O_NONBLOCK` fd-verified reads + `create_new` `0600` UUID temp file + `sync_all` + atomic rename), and `parse_login_status_output` in `src/agents/antigravity_auth.rs`.
   - Added `email` / `plan` to `ObservedAccount::SignedIn` (`src/flavor.rs`), monotonic `account_generation` + `observe_cli_login_status` in `src/agents/antigravity_account.rs`, and `session_program_status_check` in `src/agents/antigravity.rs`.
   - Updated `src/agents/antigravity_sign_in.rs`, `src/probe_antigravity.rs`, `src/probe.rs`, and `src/usage_antigravity.rs` so `agy acp`, `agy acp --login`, `agy logout` (in `SystemCli` mode; ACP `logout` preserved in `IsolatedProfile`), `agy login --status`, and `agy usage --json` always target the same credential store.
2. **Host (`crates/goat2-host-engines`, `crates/goat2-host-core`)**:
   - Added validated `useSystemLogin` config key (`"true"` | `"false"`, default `"antigravity"` instance only) in `providers/settings.rs` and exposed it via `providers/entries.rs`.
   - Added upgrade-safe one-time default resolution (`default_antigravity_uses_system_login` in `engine/acp/builtin.rs`) persisted atomically via `create_new` + `0600` + `hard_link` to `<data_dir>/providers/antigravity/.default-credential-storage` independent of the runtime token file, plus immediate `accounts.sync_auth_config` invalidation in `update_antigravity_auth`.
   - Added refcounted, flow-tracked, serialized (`auth_barrier_gate`) auth-transition admission barriers (`AuthStopMode::{Hold, Release, Recycle}`, `AuthSessionStopReport`, `pending_session_recycle`, `Actor::auth_held`, `Providers::is_auth_transition_active` in `maybe_start`) scoped strictly to Antigravity:
     - Holds admission and stops active + idle sessions before `auth_respond` code exchange and before `SetProviderInstance` commits Antigravity auth/storage changes (failing closed on stop timeouts).
     - Releases barriers on every outcome (`Succeeded`, `Failed`, `Cancelled`, driver error when acquired by that caller, channel drop) without clobbering user `self.held`, and deduplicates terminal phase updates in `watch_auth`.
     - Recycles active + idle Antigravity sessions through the admission barrier on external account switch AND external sign-out (`Authenticated` -> `Unauthenticated`), retaining `pending_session_recycle` to keep admission blocked and retry on subsequent identical probes if any actor times out.
3. **Web UI & i18n (`apps/web`)**:
   - Extracted `apps/web/src/providers/AntigravityAuthSection.tsx` and wired into `apps/web/src/providers/ProviderDetail.tsx` (neutral `"Sync with agy CLI login"` toggle for default Antigravity OAuth, collapsed summary indicator, honest account note clarifying `agy` CLI sync, live-session restart on switch, and separate desktop-app sign-in).
   - Added 6 sorted i18n keys across all 9 locales under `apps/web/src/i18n/translations/*/providers.json`.
   - Mobile (`apps/mobile`): no production files changed; existing `SettingsProviderAccountsRouteScreen.tsx` already displays `provider.auth.email`, Change account, and Sign out once host populates `auth.email`.

## Review Rounds & Audit Fixes

- **Round 1 (`gpt-6.1-terra`, `xhigh`)**: Caught 5 P1s and 2 P2s (default storage reversion after file-token sync, non-Antigravity sign-in interrupting active turns, external switch skipping active sessions, predictable temp path + post-write `chmod`, missing admission barrier during code exchange, ignored stop timeouts, external CLI `acp-auth-state.json` deletion). All fixed and covered with tests.
- **Round 2 + Confirmation (`gpt-6.1-terra`, `xhigh`)**: Caught external logout (`Authenticated` -> `Unauthenticated`) not triggering recycling, `finish_run` -> `maybe_start` race inside `Recycle`, concurrent `auth_respond` barrier bypass/premature release on duplicate rejection, and timed-out external recycle retry. All fixed with dedicated unit & host integration tests.

## Verification Receipts

- `cargo fmt --check`: PASS
- `cargo clippy -p goat2-engine-acp -p goat2-host-engines -p goat2-host-core -p goat2-contracts --all-targets -- -D warnings`: PASS (0 warnings)
- `RUST_TEST_THREADS=4 cargo test -p goat2-engine-acp`: PASS (621 lib tests + all integration tests including `acp_auth`, `probe_status`, `probe_instance`, `text_generation`, `antigravity_refresh`)
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-engines`: PASS (154 lib tests including `barrier_tests` 3/3 + integration tests)
- `RUST_TEST_THREADS=4 cargo test -p goat2-contracts`: PASS (all unit, integration, and doc tests)
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test core_behaviour -- non_antigravity_sign_in_does_not_interrupt_active_turns antigravity_auth_switch_barrier_holds_admission_and_recycles_active_on_external_switch`: PASS (2/2)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`
- `pnpm --filter @goat2/web exec vitest run --maxWorkers=2 src/providers/ProviderDetail.lifecycle.test.tsx src/providers/ProviderDetail.codeMode.test.tsx src/providers/ProviderDetail.usage.test.tsx`: PASS
- `pnpm -r typecheck`: PASS (43 workspace packages)
- `node scripts/check-ratchets.ts`: PASS (`host-core-src-lines: 152078/152090`, `file-lines-over-1000: 0/0`, `react-compiler-bailouts: 0/0`)
- `pnpm check:i18n`: PASS (9 languages, 9034 keys, 0 problems)
- `pnpm check:parity`: PASS (0 findings)
- `python3 scripts/v1-lift.py --check`: PASS (0 problems)
- Visual verification: Light and Dark mode prototype captures inspected in GOAT Browser (`Settings > Providers > Antigravity > Details`).
- `NOT RUN`: Full workspace `cargo test --workspace` (heavy full-workspace sweep deferred to CI; targeted touched crates + integration suites ran fresh); `goat2-host-core --lib` had 1 pre-existing environment-sensitive failure (`worktree::host_tests::worktree_safety_tests::unapproved_setup_script_is_rejected_fail_closed_under_strict_explicit_and_initialized_store`) unrelated to this diff (1448 passed + `claude_tui_hands_off_a_private_instance_and_releases_it_on_exit` passed with `TMPDIR=/tmp`); live macOS/Linux/Windows cross-platform CI runs on PR open.
