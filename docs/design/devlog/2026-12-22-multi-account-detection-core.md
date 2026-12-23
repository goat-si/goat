# Multi-account detection core (PR 1 of 3)

## Goal

The host knows, for every provider account, whether it can take work now, why not, and until when. A new
session that names a driver but no account starts on an account that can run. No tokens are proxied, no
accounts are rotated for load, and nothing polls in the background: every verdict comes from an error or a
usage reading an official CLI already produced.

Work class C4 (public contracts, persisted state, sign-out). Branch `feat/multi-account-1-detection-core`
into `goat2`. PR 2 adds `provider.use` and running-session switching, PR 3 the interface.

## Baseline & Audit Evidence

Baseline `0d6a765007c` (2026-12-22). Observed by reading code at that commit.

- `crates/goat2-host-engines/src/providers/usage.rs` `forget_usage` runs on every sign-in, sign-out,
  external account switch and provider settings write, and bumps `usage_epochs`. Sessions carry the epoch
  they started with, so a late report from an old account is already refused.
- `providers/auth.rs` `run_logout` holds the instance's own gate. `execute_6_7.rs` stops only sessions whose
  card names that instance. Sibling accounts are not touched today, but nothing tests it.
- `goat2-engine-codex/src/usage.rs` drops `credits`, `rateLimitReachedType`, `spendControlReached`,
  `ordinaryUsageAllowed` and `rateLimitResetCredits`, all present in the pinned 0.179.0 schema.
- Drivers replace provider error text with fixed sentences, so codes such as `oauth_organization_disabled`
  never reach the host. Classification needs the facts extracted inside the driver.
- Cursor runs over ACP (`goat2-engine-cursor`), so its errors arrive at the ACP prompt settle site.

## Decisions

1. **Facts in the driver, verdict in the host.** New `EngineEvent::AccountSignal` carries an
   `AccountSignal` (`goat2-engine-api/src/lib/account_signal.rs`): HTTP status, one code from a fixed
   allowlist, bucket, reset time, whether the provider stated that reset, and a validated appeal URL. Raw
   provider text never leaves the driver. `providers/account_health.rs` turns it into a verdict per driver.
2. **One fence.** `credential_generation` is bumped in `forget_usage`, so every path that may change the
   account invalidates its cooldowns. Signals from sessions of an older usage epoch are dropped.
3. **Persistence.** `<dataDir>/account-health.json` (0600, atomic) holds generations, cooldowns and
   quarantines, with no email, token or provider text. An unreadable file is set aside, as the instances
   file is.
4. **A quarantine ends** on re-login, sign-out, a probe that goes from signed out to signed in, a turn that
   completes on the account, or 24 hours later. The last rule covers a re-login outside GOAT with the same
   email, which no probe can tell apart. It starts no request by itself: it lets the next new session try.
5. **Model-scoped buckets** (`seven_day_opus`, `seven_day_sonnet`, `gemini`, `3p`) do not close the account.
   They are reported on an open account and block selection only for a model of that family.
6. **Usage percentages close an account only for Codex and Claude**, whose windows are hard limits. Other
   drivers close on an explicit `exhausted` flag or an error, because Cursor can go on past 100%.
7. **Codex credits.** Spent windows with spendable credits are `Closed(CreditsProtected)` unless
   `codexAllowExtraCredits` is on, then `CreditsActive`. Depleted credits or a reached spend control make
   `has_credits` false, so the state recovers with the next reading.
8. **Explicit choices are never overridden.** Only an omitted account goes through
   `resolve_driver_account`. A child task inherits its parent's account and moves off a closed one unless a
   person turned `automaticAccountSwitching` off. **It is on by default** (owner 2026-12-23, who accepts the
   providers' terms of service risk of automatic failover). It was off in the first version of this entry. An
   absent value reads as on, and only `false` is written, so the default costs no bytes.
9. **`driverDefaultAccounts` after sign-out** moves to the next open signed-in sibling, or is removed when
   there is none.
10. **Zero cold-boot bytes.** All fields are optional and skipped at their defaults. `accountHealth` is
    absent for a plain open account.
11. **Persisted cooldowns follow the account, not the slot.** The file keeps the opaque account key of each
    instance with a cooldown. A check that finds another account ends them, which covers a sign-in made
    elsewhere while GOAT was closed.
12. **A Codex reading with plan usage left ends a used-up quota** before its stated reset, because an earned
    reset may have been redeemed. It does not end a pause between requests. Claude follows the same rule (17).
13. **Some limits are not the account's.** Claude 529 counts only with a stated reset. Codex and Claude 403
    without a known code is a policy or model refusal. OpenCode 403 is a model the plan does not offer. An
    OpenCode, Pi or Omo limit counts against the upstream provider named in the model id.
14. **Antigravity 401 and 403 without a ban or verification code pause one model family for 60 seconds.**
15. **`update_settings` stays small.** The three account maps are boxed, and a peer's settings command runs on the
    heap, so its future is 112 bytes (16,336 before) and a new settings field no longer grows it.
    `ws_remote::remote_settings::tests::a_peer_settings_command_fits_a_small_thread_stack` allows 4 KiB.

### After the first independent review (2026-12-23, on `f46d656e13`)

16. **A Claude limit that names no window takes only an account window's reset.** A brief 429 took the reset of any
    used-up window, so one model's weekly limit closed the whole account for days. Only `five_hour` and
    `seven_day` stand for the account now, and the signal names the one it used. Otherwise it is a short pause.
17. **What ends a stated reset early.** A completed turn that started after the limit was last reported, or a
    usage reading taken after it that shows the limit free (Codex and Claude). A limit that names its window ends only
    when the reading holds that window. This replaces the rule that a turn never ends a stated reset.
18. **Of two stated resets the later one stands.** A short wait no longer shortens a long limit in the same bucket.
    A stated reset still replaces an estimate, also a longer one (at most 15 minutes).
19. **Codex accounts are told apart by the account id** its limits carry, together with the email, because one email
    can hold a personal account and several workspaces. Without an id two entries are never duplicates.
    `find_duplicate_sibling` takes the id of the new sign-in.
20. **Work moves past an open account that lacks the wanted model.**
21. **A refusal (401, 402, 403) counts only from a structured status**, ACP's -32000, a provider's own code, or a message
    whose first sentence is the refused sign-in. Text that quotes a tool's "HTTP 401" says nothing. Antigravity
    still reads its text, since that pauses one model family for 60 seconds at most.
22. **`workspace_*_usage_limit_reached` is a spend limit**, as in GOAT 1, so remaining credits cannot be spent.

## Files

Self-audit of this plan, 2026-12-22 (observed by reading code). NOT RUN: independent plan audit. This lane
is a worker thread and may not start child tasks (`depth_limit`), so the origin was asked to review the head
before a merge. The self-audit added the 24-hour rule above and an explicit wire name for
`claudeOAuthUsageChecks`, which the camel-case rule would have written as `claudeOauthUsageChecks`.

- Contracts: `usage.rs`, `provider.rs`, `settings.rs`, `subscribe/client_frame_host_settings.rs`, codegen list,
  generated bindings; `packages/contracts/src/{settings.ts,agentSurface/settingsAccess.ts}`;
  `goat2-host-ports/src/control/settings.rs`; `execute_8_9_14.rs`; the phone policy and every exhaustive match.
- Engines: `goat2-engine-api` signal type and parser; emit sites in Codex, Claude, ACP (Antigravity, Grok,
  Cursor, registry agents), OpenCode and Pi/Muse.
- Host: `providers/account_health.rs` (pure), `providers/account_select.rs` (state wiring), `usage.rs`,
  `entries.rs`, `auth.rs`, actor `engine_events.rs`, `child_start.rs`.

## Tests

Most were written beside the code. Shown to fail first: a request pause must outlive a healthy usage reading.
The sign-out test was checked by removing the code it guards.

1. Classification table per driver, including terminal codes that are never retried, 402 as billing, OpenCode
   Go 403 as unsupported, Grok privacy mode apart from revoked sign-in, Antigravity usage-view text ignored.
2. Codex credits: has, unlimited, balance, setting off and on, depleted, reset credits.
3. Official reset replaces an estimate and never the reverse; generation bump; walk-cut ends.
4. Duplicate sign-in detection; sign-out leaves the sibling's session, cooldown and usage; default promoted.
5. `wire_budget`, `rc3_forward_compat`, `settingsAccess.test.ts`, layers, ratchets, format, Clippy.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/multi-account-1-detection-core` | this lane | PR 1 | see the pull request |

## Verification Proofs

Observed on 2026-12-23 on macOS at `de50014c14`. The commit after it changes only this entry. Pull request #7067.

- `cargo clippy --workspace --all-targets --locked -- -D warnings` -> exit 0. `cargo fmt --check` -> clean.
- `cargo test -p goat2-contracts -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-claude
  -p goat2-engine-opencode -p goat2-host-engines -p goat2-host-ports` -> 3,489 passed, 0 failed, with
  `rc3_forward_compat` and `generated`.
- `cargo test -p goat2-engine-acp -p goat2-engine-cursor -p goat2-engine-sdk -p goat2-fleet` -> 1,704 passed,
  2 failed (below), `timeout_kills_grandchild_process_group` left out.
- `cargo test --lib` for `goat2-host-core`, `goat2-host-kit`, `goat2-host-ws`, `goat2-host-mcp-dispatch` and
  `goat2-host-cli` -> 2,511 passed, 1 failed (below).
- `cargo test -p goat2-host-ws --test wire_budget` -> 6 passed. The account settings test checks that the
  eight settings add no bytes at their defaults.
- `goat2-host`: `account_health`, `core_behaviour`, `acp_registry`, `provider_switch`, `remote_settings`,
  `worktree_restore`, `remote_settings_mcp`, `fleet_work`, `mcp_provider`, `provider_skills` -> 466 passed.
- Mutation check of the sign-out test: without the promotion it fails on the default account, without the
  generation bump it fails on the old cooldown.
- `pnpm check:ratchets`, `check-layers.py --manifests` -> pass. `pnpm -r typecheck` passed at `8cfa74e941`. No
  TypeScript changed after it.

After the review (decisions 15 to 22), on the code of the commit that adds them:

- Workspace Clippy with `-D warnings`, `cargo fmt --check`, `pnpm check:ratchets`, `check-layers.py --manifests` -> pass.
- The same contract and engine crates -> 3,508 passed. ACP, Cursor, SDK and fleet -> 1,707 passed, 2 failed (the
  first two below). Host library crates -> 2,525 passed. `wire_budget` -> 6 passed. `goat2-host` -> 467 passed.
- A later move of three functions into `engine/inner_account.rs` -> `goat2-engine-claude` 400 passed, and Clippy again.
- With each of the fixes 16 to 22 undone in turn, its new test fails.

Three existing tests fail on this Mac on the base commit `0d6a765007c` too:

| Test | This branch | Base |
|---|---|---|
| `antigravity_sign_in::tests::code_login_rejects_huge_no_newline_stdout_boundedly` | failed in the full suite, passed 3 of 3 alone | failed 1 of 2 full suites |
| `pi::probe::tests::version_probe_bounds_stdout_stderr_and_kills_process_group_on_timeout` | failed in the full suite, passed 3 of 3 alone | failed 2 of 2 full suites |
| `mcp::thread_groups::tests::force_stop_answers_when_the_engine_never_stops` | failed 15 of 15 runs of its group, passed 5 of 5 alone | failed 15 of 15 runs of its group |

`grok_sign_in::tests::timeout_kills_grandchild_process_group` can hang when its child is killed before it writes
its pid. It passed alone and was not compared with the base.

An independent review of `f46d656e13` asked for the changes in decisions 15 to 22. Each has a test that fails without it.

NOT RUN: review of those changes, live provider accounts,
the packaged app, Linux and Windows, the full `ci:full` suite.

## Open Gaps

- `find_duplicate_sibling` has no caller yet. PR 2 and PR 3 call it when a sign-in finishes. The providers
  list already shows a duplicate through `accountHealth.duplicateOfInstanceId`.
- `resolve_driver_account` serves child tasks that inherit an account. No request names a driver without an
  account today. PR 2 adds that path.
- The providers list is not sent again at the moment a cooldown ends. Selection judges it live, and a client
  can compare `cooldownUntil` with its clock.
- Grok's `-32003` as a rate limit comes from the lane brief. No recorded frame in this repository shows it.
- The reset shown to a person for a Claude limit, and the time a limited thread waits for, can still come from
  one model's weekly limit, as before this branch. Only the account's own state was corrected.
- PR 2: `provider.use`, `runningSessionSwitchPolicy` and `claudeOAuthUsageChecks` behavior.
- PR 3: interface.
