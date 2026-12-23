# Multi-account MCP, CLI and remote hosts (PR 2 of 3)

## Goal

An agent or a person at a terminal can see every provider account on every reachable machine, choose the default
account of a provider, pause, rename and order accounts, and start work on a named account without changing the
machine's default. Work that names no account starts on one that can run.

Work class C4 (public tool contracts, peer contract, sign-in). Branch `feat/multi-account-2-mcp-cli-remote` into
`feat/multi-account-1-detection-core` (#7067). PR 3 adds the interface.

## Baseline & Audit Evidence

Baseline `f46d656e13`. Observed by reading code at that commit.

- `resolve_driver_account` serves only `move_off_closed_account`. `find_duplicate_sibling` has no caller outside tests.
- `auth_respond`, `auth_complete` and `watch_auth` store `Succeeded` first and check the account afterwards, so a
  duplicate is visible as a finished sign-in before anything can refuse it.
- `remote_child_selection` fills in the parent's account when a remote task names only a model. The peer cannot tell
  that request from one that names the account.
- `peer_launch.rs` chooses `model_selection`, then `fallback_model_selection`, then `codex`. It checks no account health.
- `thread.launch` refuses a `modelSelection` without `instanceId`.
- `provider.set_default` changes `textGenerationModelSelection`. It does not touch `driverDefaultAccounts`.

Plan audit round 1 (independent, `claude-opus-5-6`, 2026-12-23): FAIL, no P0, six P1, all accepted. One P2 suggestion, leaving
`appealUrl` out of `provider.list`, was declined. Round 2: NEAR-PASS, no P0, four P1, all accepted before code.

## Decisions

1. **Two forms of one capability.** Peers read `multi_account_settings/1` in the mesh hello. Clients read
   `host_status.multiAccountSettings`. An absent flag means an older host.
2. **The machine that runs the work chooses the account.** The launch request says when the account was omitted. The
   selector (driver, and the agent for registry providers) goes only to a peer that advertises the capability, because older peers refuse unknown fields.
3. **An explicit account is a pin for that thread or task.** It writes no setting and asks for no approval. A paused
   account is refused with `account_paused`. A paid API key account is allowed when named and never chosen when omitted.
   An account whose sign-in the provider closed (revoked, deactivated, organization disabled) is refused with
   `account_closed`. A refused bill does not count, since paying it needs no new sign-in. A signed-out account is refused
   with `provider_unavailable` when a run starts at once. A thread without a first message may still be made on it.
4. **An omitted account goes through `resolve_driver_account`**, for the driver named or else the caller's driver. This
   replaces decision 8 of PR 1 for launches and tasks, where a child stayed on its parent's account while it was open.
   Paused, signed-out, turned-off and failing accounts are passed over, and so is one without the model asked for. An
   account whose limits are used up is passed over only while `automaticAccountSwitching` is on. It is on by default
   (owner, 2026-12-23). Off, the start is refused with `no_open_account`, the reason and the reset time. An API key in the
   built-in slot is not used while a subscription is signed in, unless a person made it the default.
5. **A sign-in is checked before it is stored as finished.** The account is probed first. A duplicate ends the flow as
   failed with `duplicate_account`, names the sibling and signs the new slot out. The driver's default slot is exempt.
   A slot that shares its credential folder with another instance is refused without a sign-out, because that would sign
   the sibling out too. `auth_start` can finish at once, so it takes the same check.
   Codex accounts are compared by account id, since one email can hold several workspaces. An account whose identity the
   provider does not report cannot be compared and is accepted. The sign-in command answers
   at once and the check runs in the background, so it never holds up other commands.
6. **`provider.use` shares the approval gate of `provider.set_default`** and writes one map entry on the owning host.
7. **The owning host edits one account entry at a time.** Remote and local callers send the same small edit, applied under
   the owner's settings lock with a durable receipt, so two edits of different accounts both survive.
8. **`allHosts` is read-only and bounded.** Each unreachable or older machine is a row with its reason. It never fails
   the whole answer.
9. **A retry keeps the account its thread has.** The thread of a request key is looked up before an account is checked or
   chosen, on this machine and on the peer.
10. **Follow-ups from the review of PR 1.** A turn that started before a revoked sign-in no longer reopens the account. For
    Codex only an account check ends a used-up quota early, since an idle session can repeat old limits. A sign-out never
    moves the default to an account that kept its sign-in in the same folder.
11. **A removed account takes its default, order and pause entries with it**, so a later account with its id starts clean.
12. **A failed check does not lift a limit.** A used-up account stays the end of the search when its check fails, so with
    `automaticAccountSwitching` off the start is still refused.
13. **The host remembers how each account signs in**, by key or by subscription, in `account-health.json`. The memory
    survives a new check, a late one and a restart. After a new sign-in or a change of its home, environment or another
    setting that can change the sign-in, a former subscription counts as unknown until the next check. While another
    subscription is signed in, nothing that names no account starts on it, and that includes the built-in slot when nobody
    chose a default. With `automaticAccountSwitching` off, or with no other open account, the start is refused as retryable
    and names the account being checked. A change of `codeMode`, `autoCompactWindow`, the name or the on/off switch keeps the
    account's limits and kind.
14. **A sign-in check reads again when another entry changed meanwhile.** The default entry signs in without a check of its
    own, so the check of the added entry has to notice it.

## Work phases

| Phase | Scope | Proof |
|---|---|---|
| 1 Roadmap | this entry and the plan unit | plan audit |
| 2 Host core | capability, account guard and selection, duplicate sign-in | engine and contract tests |
| 3 MCP | `provider.use`, `provider.update`, `provider.list`, catalog | registry, policy and remote tests |
| 4 Starts | `thread.launch`, `task.create`, peer launch | local and two-host tests |
| 5 CLI | `goat2 provider` commands and the shared host target | parser and end-to-end tests |
| 6 Delivery | gates, independent review, stacked pull request | commands below |

## Tests

Each is written to fail on the baseline first.

1. The hello and `host_status` carry the flag; an older frame reads as unsupported; the settings future stays below 16 KiB.
2. `provider.use` refuses an unknown instance and another driver's instance, asks for the settings approval, and changes
   only the target machine.
3. Pausing one account keeps the others; order refuses ids of another driver; a list with one dead peer still answers.
4. A duplicate is refused on all four completion paths and the sibling stays signed in. The slot ends signed out when its
   credentials are provably its own; otherwise nothing is signed out and the message says so.
5. Explicit, paused, omitted with a closed default, omitted with only a paid key left: locally and on a peer.
6. Every CLI command with `--json` and `--host`; `ambiguous_host`; `driver:alias` in any letter case.

## Verification Proofs

### Phase 3, MCP tools (base `3a86b213d2`)

- Shown failing first: `provider_accounts_mcp` (9 tests, every call through the MCP router, up to 25 machines) on the
  base, the outside-client, remote-policy, circuit and alias redaction tests with their source change taken out.
- Not shown failing first, written with the code: the unit tests of the email mask, the closed account row, the bounded
  wait and the failure classes.
- Green after: ten crates (`goat2-host-api`, `-ports`, `-engines`, `-core`, `-control-runtime`, `-mcp`, `-mcp-catalog`,
  `-mcp-dispatch`, `-ws`, `goat2-engine-acp`) and eight `goat2-host` suites, except two headless browser tests of
  `goat2-host-mcp-dispatch` that fail on the base too. Clippy with `-D warnings`, discipline, ratchets and layers pass.
- `provider.update` applies the account fields before `enabled` and `codeMode`, the other way round than planned. An older
  machine then refuses a mixed call before anything changed, where the planned order would leave half of it applied.
- Found on the way: a `codeMode` change from another machine dropped the last check of the account and started no new one, so
  each later read of that machine waited 20 seconds. The owner now checks again.
- Found on the way: the name of the entry in a `duplicate_account` failure went to other machines without the owner's
  redaction.
- NOT RUN: two real machines over Pen 2, a real provider sign-in, macOS and Windows.

### Phases 2, 4, 5 and the merged branch (base `83b874ec9d`)

Observed on 2026-12-23 on Linux. PR 1's head was merged, not rebased, because the branch already held tested merges.

- Sign-in check: 25 tests. Removing the account id, the question to a sibling, the shared folder rule or the Codex
  session rule makes at least one fail.
- Starts: 4 tests with one or two hosts in `remote_dispatch_pen2/start_accounts.rs`. Removing the check of a named
  account, the peer's choice or either retry lookup makes at least one fail.
- Switching off and on: 2 tests in `account_start_tests.rs` failed before the rule was added.
- CLI: 147 crate tests and 13 end-to-end tests with the real binary on scratch hosts.
- `provider_lock` changed: a child that names only a model runs on the account of the same provider that has it. It was
  refused before. A model no account lists is still refused.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`, ratchets, layers, discipline, surface parity, the
  catalog generator and `pnpm -r typecheck` pass.
- 18 crates: 7,209 tests passed and 4 failed. All of `goat2-host`: 2,035 passed and 5 failed. After the `provider_lock`
  change and a build of `goat2-sandbox`, the failing suites were run again and pass, except the two headless browser tests
  of `goat2-host-mcp-dispatch`, which fail on `83b874ec9d` on this machine too. Three of the failures did not come back
  (`a_slow_probe_never_holds_other_commands` and two in `goat2-client-ffi`).
- NOT RUN: live provider accounts, two real
  machines, macOS and Windows, the packaged app, `ci:full`.

### Review round 1 (independent, `claude-opus-5-6`, head `a1709f82b4`)

REQUEST_CHANGES with two P1 and two P2, all accepted (decisions 3 and 12 to 14).

- Failing first: seven unit tests in `account_start_tests.rs` and `sign_in_check_tests.rs`, and two tests in
  `remote_dispatch_pen2/start_accounts.rs` that use `thread.launch` and `task.create` on this machine and on a second one.
- Seven mutations, one for each new rule, are each caught by at least one test.
- Green after, on Linux with `d90ec538fc` merged: 13 crates with 5,425 tests passed and 2 failed (the two headless browser
  tests named above), all of `goat2-host` with 2,046 passed, the sign-in check tests 50 times in a row, workspace Clippy
  with `-D warnings`, the catalog generator, ratchets, layers, discipline, `pnpm -r typecheck`, `goat2-client` (2,768) and
  `packages/contracts` (1,114).
- CI on `a1709f82b4` found a test variable that Windows does not need to be mutable. Fixed here.
- Written after the fix: the test that the kind of an account survives a restart, and its removal with the account.

### Review round 2 (independent, `claude-opus-5-6`, head `9578ffb01b`) and the new default

The four findings of round 1 were confirmed as fixed. One new P1 and one P2, both accepted (decision 13).

- Failing first: two unit tests in `account_start_tests.rs`, and two tests in `remote_dispatch_pen2/start_accounts.rs` that use
  both tools on this machine and on a second one. Six mutations are each caught by at least one test.
- An existing `goat2-host-core` test caught a draft that also treated `readMiniMaxCodeQuota` as harmless: turning it off has
  to drop the usage it read. That key resets the account, as before.
- The rules for one account edit moved from `goat2-host-core` to `goat2-host-engines` (`providers/account_edit.rs`), since the
  merged `goat2-host-core` was 37 lines over its limit. No refusal changed.
- #7129 and #7131 were picked from `goat2`: `7ebcdfd4be` lacks both, which fails two `goat2-client-core` tests and one ratchet.
- Green after, on Linux with `7ebcdfd4be` merged: all of `goat2-host` (2,048), 11 crates with 5,411 passed and only the two
  headless browser failures named above, workspace Clippy, `goat2-client` (2,796), `client-runtime` (4,674),
  `packages/contracts` (1,115), `pnpm -r typecheck` and the repository checks.
- #7067 turned `automaticAccountSwitching` on by default. Its test of a child whose parent's account is used up expected the
  child to stay there with switching off. It now expects `no_open_account` with the reset time, as decision 4 says.
- CI on `9578ffb01b` failed once in `provider_accounts_cli`: the test read the machine id before the host had it. The test
  waits for it now, and passed 50 of 50 runs under CPU load.

## Open Gaps

- A refusal from another machine names the time an account opens again in its message only. `details.retryAt` exists for work
  on this machine, because peer errors carry no details and older machines refuse unknown fields.
- No test covers a remote start on a machine without the capability that names no account (the `accountNote` answer), or a
  machine updated between two attempts of one request.
- `claudeOAuthUsageChecks`, which `goat2 provider policy --passive-only` sets, is read by no code yet.
- The Claude and Codex drivers say that system credential entries are named by folder. That was not checked on a Mac.
- PR 3: interface. `runningSessionSwitchPolicy` is stored by `goat2 provider policy` and has no effect on running
  sessions yet.
