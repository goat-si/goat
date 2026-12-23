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
4. **An omitted account goes through `resolve_driver_account`**, for the driver named or else the caller's driver. This
   replaces decision 8 of PR 1 for launches and tasks, where a child stayed on its parent's account while it was open.
   When no account can run, the start is refused with the reason and the earliest reset time.
5. **A sign-in is checked before it is stored as finished.** The account is probed first. A duplicate ends the flow as
   failed with `duplicate_account`, names the sibling and signs the new slot out. The driver's default slot is exempt.
   A slot that shares its credential folder with another instance is refused without a sign-out, because that would sign
   the sibling out too. `auth_start` can finish at once, so it takes the same check.
   An account whose identity the provider does not report cannot be compared and is accepted. The sign-in command answers
   at once and the check runs in the background, so it never holds up other commands.
6. **`provider.use` shares the approval gate of `provider.set_default`** and writes one map entry on the owning host.
7. **The owning host edits one account entry at a time.** Remote and local callers send the same small edit, applied under
   the owner's settings lock with a durable receipt, so two edits of different accounts both survive.
8. **`allHosts` is read-only and bounded.** Each unreachable or older machine is a row with its reason. It never fails
   the whole answer.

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

## Open Gaps

- PR 3: interface. `runningSessionSwitchPolicy` is stored by `goat2 provider policy` and has no effect on running
  sessions yet.
