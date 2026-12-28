# UCP P0 CLI Sign-In Handoff, `--resume`, and Stale PATH CLI Doctor Check

## Goal

Ship UCP PRD PR-2 and PR-3 strictly within `crates/goat2-host-cli/**`:

1. **PR-2a (`Credentials` page open):** Open/display the sign-in page before checking interactive terminal capability so users and operators receive the sign-in page even on credential/code flows.
2. **PR-2b (Non-destructive agent thread handoff):** When `goat2 provider login` (or `goat2 provider add --login`) is invoked from an agent thread shell, preserve the active sign-in flow on the host instead of cancelling it, returning a structured non-destructive `needs_person` response (exit code `2`) containing `needs_person: true`, `flowId`, origin-only `origin`, `resumeCommand`, and clear instructions.
3. **PR-2c (`--resume <flow_id>`):** Support `goat2 provider login [<account>] --resume <flow_id>` (with help text, validation, remote `--host`, and JSON/human output) so a human or subsequent step can attach to and complete an active pending sign-in flow without restarting it.
4. **PR-3 (Stale PATH CLI detection in `goat2 doctor`):** Detect when the invoked `goat2` CLI version differs from the running `goat2-host` version, locate the bundled CLI binary (running host sibling, server install prefix, or desktop app bundle), and emit an actionable `Status::Warn` (`host.version`) naming the invoked path, bundled path, and exact fix command (`ln -sfn ...` on Unix; `Copy-Item -Force ...` on Windows), with a clean pass when versions match.

## Baseline & Audit Evidence

- **Baseline commit:** `531bb3e7db` (`origin/goat2`), audited 2026-12-28.
- **Audit findings (inferred from reading baseline `531bb3e7db`):**
  - `crates/goat2-host-cli/src/cli/domains/sign_in.rs:384-392`: `ProviderAuthInteraction::Credentials` checked `!can_type` and returned `Err(needs_terminal("to type the key"))` without ever calling `show_page_of(page, None)`, and `sign_in::run` unconditionally called `sign_in.cancel(client, state).await` on any `show()` error, aborting flows invoked from agent thread shells.
  - `crates/goat2-host-cli/src/cli/args/accounts.rs:106-116,421-434`: `goat2 provider login` required a positional `<account>` and had no `--resume <flow_id>` option.
  - `crates/goat2-host-cli/src/cli/domains/doctor_check.rs:142-154,239-250`: `versions(host, own)` warned generically without reporting the invoked CLI binary path, discovering the bundled binary path, or printing a copy-pasteable fix command.
  - `crates/goat2-host/tests/provider_accounts_cli.rs:792-800` (outside lane file scope): existing host integration test asserts the pre-PR-2 behavior (`exit 1` and `interactive_terminal_required` on stderr) when `GOAT_THREAD_ID=thr_test` runs `goat2 provider login codex-2` on a `Credentials` flow.

## Decisions

1. **Dedicated `CliOutcome::NeedsPerson(Value)` (exit code `2` / `EXIT_NEEDS_APPROVAL`)** — chosen over `CliOutcome::Error` (exit 1) or `CliOutcome::Applied` (exit 0) so scripts never mistake a pending handoff for completed sign-in, while `--json` emits top-level `"status": "needs_person"`, `"needs_person": true`, `"signedIn": false`, `"flowId"`, origin-only `"origin"`, `"resumeCommand"`, `"instructions"`, and `"message"` through full output redaction.
2. **Preserve non-thread non-TTY cancellation** — when `!can_type && !console.in_thread()`, `sign_in.rs` continues cancelling flows begun here and returning `interactive_terminal_required` (exit 1), matching existing non-thread piped behavior.
3. **Optional `<account>` with `--resume <flow_id>`** — `goat2 provider login --resume <flow_id>` resolves the account by matching `auth_flow.flow_id` across the machine's providers (or verifies the flow against `<account>` when both are passed) and attaches with `begun_here = false` without sending `ClientFrame::ProviderAuthStart`.
4. **Strict disjoint file scope** — did not modify `crates/goat2-host/tests/provider_accounts_cli.rs` (outside lane scope `crates/goat2-host-cli/**`); documented it below as an Open Gap for follow-up alignment.
5. **Pre-PR review model compliance** — independent read-only review ran on Gemini Neon (high) rather than `gpt-6.1-terra` per owner override.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ucp-p0-cli-signin-doctor` | UCP P0 CLI Sign-In & Doctor lane | `crates/goat2-host-cli/**`, `docs/design/devlog/2026-12-29-ucp-p0-cli-signin-doctor.md` | `648b5b662e` (+ devlog commit) (2026-12-28) |

## Verification Proofs

- **Red-first proof (observed on pre-implementation baseline with new tests added):**
  - `cargo test --locked -p goat2-host-cli -- credentials_branch_shows_page_before_can_type_check login_resume_flag_parses_and_shows_in_help doctor_version_mismatch_names_bundled_path_and_fix_command` -> FAILED (`0 passed; 3 failed`):
    - `credentials_branch_shows_page_before_can_type_check`: `page_shown` was `None` instead of the sign-in URL.
    - `login_resume_flag_parses_and_shows_in_help`: `unknown option for provider login: --resume`.
    - `doctor_version_mismatch_names_bundled_path_and_fix_command`: fix lacked actionable `ln -sfn` / `Copy-Item` command.
- **Green verification (observed on commit `648b5b662e`):**
  - `cargo fmt --all -- --check` -> exit `0`
  - `cargo clippy --locked --all-targets -p goat2-host-cli -- -D warnings` -> exit `0` (0 warnings)
  - `cargo test --locked -p goat2-host-cli` -> exit `0` (`238 passed; 0 failed; 0 ignored`)
  - `find target -maxdepth 4 -name '*.dSYM' -type d 2>/dev/null | wc -l` -> `0`
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit `0` (`discipline: 0 finding(s)`) on `1fd3f0a8ba` (re-run on final commit before push)
  - `scripts/disk-preflight.sh` -> reported `186 GB free` OK, then exited `1` inside `scripts/dev-machine-check.sh` because this worker host lacks owner-managed `kache` and `libssl-dev` (`openssl-sys` is not in `goat2-host-cli`'s dependency tree; global machine config was not modified per `AGENTS.md` §7).
- **Independent pre-PR review (reported by read-only Gemini Neon High reviewer on `1fd3f0a8ba`):**
  - Verdict: `REQUEST_CHANGES` solely for 1 out-of-scope **P1** (`crates/goat2-host/tests/provider_accounts_cli.rs:792-800` asserting pre-PR-2 exit 1 inside `GOAT_THREAD_ID=thr_test`).
  - All in-scope code (`crates/goat2-host-cli/**`) had zero P0/P1 findings; all actionable in-scope P2/P3 suggestions (executable + `current_exe` PATH match, native Windows path joins, healthy-path probe short-circuit, empty `LOCALAPPDATA` guard, `flowId` guard on `resumeCommand`, remote `--resume --host` and `add --login` in-thread tests) were implemented and verified in `648b5b662e`.
- `NOT RUN:` `cargo test --locked -p goat2-host --test provider_accounts_cli` (outside lane file scope; expected to require updating lines 792-800 for the new non-destructive agent thread handoff behavior); `cargo xwin clippy --target x86_64-pc-windows-msvc` (cross-toolchain not installed on this Linux worker; Windows `cfg` paths audited manually by reviewer and lane).

## Open Gaps

1. **P1 (out-of-scope follow-up):** Update `crates/goat2-host/tests/provider_accounts_cli.rs:792-800` (`a_secret_is_typed_at_a_terminal_and_never_shown`) to assert the new PR-2b agent-thread handoff contract (`exit_code == 2`, `stdout` contains `Sign-in needs a person` and `--resume`, no secret/OAuth state leaked, and `here.accounts.cancelled` stays length 1 so the thread-shell flow is preserved). Next step: update in the coordinator merge/stack follow-up PR touching `crates/goat2-host/tests/`.
2. **P2 (optional follow-up):** In `crates/goat2-host-cli/src/cli/domains/sign_in.rs`, consider whether non-thread non-TTY invocations (`!can_type && !in_thread() && begun_here`) with explicit `--handoff` should skip launching an external browser/Aside tab when the flow is about to be cancelled immediately.
