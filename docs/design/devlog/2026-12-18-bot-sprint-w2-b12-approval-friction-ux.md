# Bot sprint W2-B12: approval friction (B-12)

## Goal

A person answers the one approval card they see by typing a short word ("yes", "승인", "no", "거절") instead of
tapping it, and controls connector tools per tool with four tiers (Always allow, Auto review, Ask every time, Block).
Every approval stays single-use and bound to the exact request; nothing typed in chat ever creates a standing grant.

## Baseline & audit evidence

- Base: `origin/goat2` at `7bb52514635208aff1d439c444ac1e53d0073184` (2026-12-18).
- Read from code at that base (inferred):
  - `crates/goat2-host-connectors/src/policy.rs` `StandingGrantStore::evaluate_d5_call` consumed receipts while
    deciding; the gateway (`crates/goat2-host-mcp/src/oauth/gateway.rs`) called it in its pre-dispatch loop.
  - `BotScopeEvaluator::disallowed_tools_for_engine` (`scope.rs`) has no callers, so a tool list filter has to live
    in the gateway's `tools/list` answer to reach the agent.
  - `crates/goat2-host-ports/src/control/settings.rs` `PERSON_ONLY_KEYS` has 35 keys; `is_person_only` is the
    canonical check.
  - `crates/goat2-host-core/src/core/commands/execute.rs` already derives "local person" for part 4
    (`conn_id != 0 && conn_alive && !restrict_workspace`); phone connections run with `restrict_workspace`.
- `$cxc-loop` is not installed on this VM; the lane followed Plan, Audit, Build, Check, Done by hand.

## Decisions

1. **Binding frame.** The binding rides on a new `send_chat_approval` client frame. Adding a field to
   `ClientFrame::SendInput` would have touched about 200 constructor sites in 15 crates, including
   `goat2-host-scheduler`, which this lane must not touch. The composer sends `send_chat_approval` only when its
   own word check matches and exactly one eligible card is visible; anything else stays a normal `send_input`.
2. **Binding fields** (`ChatApprovalTargetBinding`, `crates/goat2-contracts/src/card.rs`): content hash over
   `[requestId, kind, summary, context, itemId, expiresAt]`, card revision = `openedAt` ms, expiry = `expiresAt` or
   `openedAt` + 10 minutes. Client and host compute the same values; no fold or log field was added.
3. **Identity gates.** Gate 1a: `is_person_composed_input`. Gate 1b: the connection layer. The local UI socket
   (token-authenticated) maps to `LocalOwnerApp`; a phone socket must pass `PhoneSession::may_answer_chat_approval`
   (listed pairing, owner trust, `orchestration:operate`, still admitted, never a temporary web session or an
   unlisted account-verified browser). Every other caller (`Host::command` from MCP, peers, tests) is `Other` and
   refused. Messenger channels stay off (`ALLOW_CHANNEL_CHAT_APPROVAL = false`).
4. **Eligibility** (`ineligible_reason`): kind must be `approval`; computer-use app grants, phone waits, bot
   escalations (local or not, stricter than the brief), connector installs, permanent email deletion, email sends,
   high-risk one-shot actions and any token where `is_person_only` is true need a tap.
5. **Tier default.** Explicit per-tool tiers are enforced at once. The default tier for write tools without their own
   tier (`defaultWriteTier`) is off by default and set by the person in the Connectors Hub, because the mobile
   approval UI ships in W2-B09 (AGENTS.md: split features ship behind a switch). With it off, the D5 defaults apply.
6. **Receipt consumption at dispatch.** The gateway's D5 loop now uses `peek_d5_policy` and reserves receipts; all
   reserved receipts (card receipts and the caller's header receipt) are consumed in one all-or-nothing call right
   before the upstream send. Request-bound receipts are invisible to the legacy receipt paths.
7. **Auto review classifier.** Production classifier uses the host's background text-generation model through the
   same one-shot structured generation used for commit text (no thread, no acting tools, empty private folder),
   bounded to 3 s by the evaluator; untrusted or unknown run provenance escalates without calling it.
8. **Subagents.** Grok 4.7 (connectors slice) and Kimi 3.1 (web slice) were launched as briefed. Both first runs ended on
   provider rate limits (HTTP 429). Grok's partial connector work was kept and finished by the lane; Kimi's retry
   delivered the web slice, which the lane then fixed (tests, i18n, ratchets).

## Branch and commits

- Branch `feat/bot-sprint-w2-b12-approval-friction-ux`; commits listed in the PR body (head SHA in the READY report).

## Verification

Fresh runs, Linux `cc-*` VM, `CARGO_INCREMENTAL=0`:

- `cargo test -p goat2-contracts -p goat2-host-connectors -p goat2-host-ports -p goat2-host-core -p goat2-host-ws -p goat2-host-mcp`
  at `9bf195de0f`: 2,877 passed, 0 failed, 2 ignored (168 test binaries).
- `cargo clippy --all-targets -- -D warnings` on the same six crates at `9bf195de0f`: exit 0.
- `cargo fmt --all -- --check`, `python3 scripts/check-layers.py --manifests`, `pnpm check:ratchets`,
  `pnpm check:i18n`, `pnpm lint:oxlint`, `git diff --check` against the base: exit 0.
- `apps/web` `pnpm run typecheck`: exit 0. Targeted Vitest (6 lane test files): 48 passed.
- Full `apps/web` `pnpm test` at `2c3227d9b9`: 9,349 passed, 7 failed, 1 skipped. The 7 failures are in
  `developerSettings`, `recessedPrecisionGate`, `ProofTimelineCard` and `liveVoiceV2`, which fail the same way on an
  exported copy of base `origin/goat2` on this VM (see "Web suite note").
- The commits after `9bf195de0f` only drop trailing blank lines and edit this devlog.

## C-Gate verdict

Astra 6.3 (`high` / `default`), one reviewer conversation continued throughout: round 1 FAIL (4 P1), round 2 FAIL
(3 P1), round-2 fix verification FAIL (1 P1, per-item identity), scoped verification at `29d658b449` FAIL (same P1,
race), scoped verification at `9bf195de0f` **PASS (0 P0 / 0 P1)**. The scoped verifications went past the two-round
cap in `docs/lanes/PART1.md` at the lane coordinator's request (its brief asks to continue the reviewer until 0 P0/P1).
Open P2/P3 items, fix-forward: bot allow and its receipt are two files with compensating rollback; the streaming
redactor's 64-byte tail on a quiet SSE stream; GOAT 1's composer draft/navigation recheck after the async binding.

## Open items

- Mobile approval UI for `external_action` cards and chat approval: W2-B09.
- Peer connector proxy (`crates/goat2-host-ws/src/peer_mcp_proxy.rs`) keeps its existing D5 checks; tiers apply on
  the machine that owns the connector.


## C-Gate round 1 (Astra 6.3, high/default) and fixes

Round 1 at `5145541d78`: FAIL, 0 P0 / 4 P1 / 3 P2. All addressed:

- P1 gate 1a took fixed person provenance: authorship is now read from the command path
  (`crates/goat2-host-ports/src/core/chat_approval.rs` `input_provenance`: UI socket or not, inside an agent code
  cell or another machine's write or not), separate from the session gate. Test: a frame on the local UI task inside a
  remote-write scope is refused (`chat_approval_host_tests.rs`).
- P1 card receipts were keyed on the whole JSON-RPC envelope: they now bind the canonical action (tool + canonical
  arguments + policy version, `gateway_tiers.rs` `action_hash`), and a caller may name the card with
  `x-goat-approval-request` (only that card's receipt is then spent). Test: retry with a fresh RPC id and reordered
  arguments passes once; a wrong request id is held.
- P1 an auto-review escalation held an external send even after a person approved it: a matching receipt now sends
  it; a classifier block stays final (`tool_policy.rs` `decide_external_send`).
- P1 scoped approvals could commit the durable grant without the receipt: the standing grant and its receipt now land
  in one write (`add_grant_with_request_bound_receipt`), and a failed bot-allow write removes the receipt again.
  Failure-injection tests break each store file and check nothing is committed and the card stays pending.
- P2 receipts were consumed before request preparation: `Upstream::prepare` (address check, client) runs first, then
  consumption, then `dispatch`.
- P2 "always" scopes were offered on tools with an explicit tier that would keep asking: such cards offer only once.
- P2 SSE `tools/list` filtering buffered the whole stream: `SseToolListFilter` filters event by event (multi-line
  `data:` joined per the SSE format).
- GOAT 1 parity: the composer shortcut is skipped when the message carries attachments or added context, and one chat
  approval runs at a time (`requests/chatApproval.ts` `answerFromChat`).

## Ratchets

- `host-core-src-lines` (PART_HOT_W4 §4, base 91,486 of 91,495): the chat-approval logic and the auto-review classifier
  live in `goat2-host-ports` (`core/chat_approval.rs`, `core/connector_auto_review.rs`); host-core keeps the actor
  message, `Actor::chat_approve` and the command arm. The pure request-shaping half of `core/phone_wait_auth.rs`
  (`wanted`, `phone_device`, `opened_request`) moved to `goat2-host-ports` `core/phone_wait_request.rs` unchanged,
  re-exported at its old path. Result 91,397 (lowerable; the max is left for concurrent lanes).
- Web: all new UI text goes through `webT` with keys in all 9 catalogs; no file over 1,000 lines; no native `title`
  tooltip; no React Compiler bailouts.


## C-Gate round 2 and fixes

Round 2 at `420e4e618b`: FAIL, 0 P0 / 3 P1. Addressed in `df3e186968`:

- P1 web type error (`confirm` returned the pinned target): returns a boolean; `apps/web` typecheck passes.
- P1 per-item approval identity: a card receipt carries the thread whose held call it approved (from the card's
  origin); the gateway spends only receipts of the calling token's thread. `x-goat-approval-request` takes a
  comma-separated list so each card of a held batch can be named.
- P1 per-bot read-only allow unreachable: precedence is explicit Blocked, then the bot's read-only allow, then the
  tool's tier, then the default write tier; cards offer only scopes the effective policy would honour.
- P2 fixed: request fully built before receipts are consumed; older remote snapshots without `connectorTools`.
- P2/P3 fix-forward (AGENTS.md review rules): bot allow and its receipt are two files with compensating rollback; the
  streaming redactor's 64-byte tail on a quiet SSE stream (existing behaviour of every gateway stream); a GOAT 1-style
  draft/navigation recheck after the async binding (the host's authoritative match still refuses a changed card).

## Red-first proof

Each mutation was applied, its test run, and the file restored (`git checkout`), at `df3e186968`:

| Mutation | Test that turns red |
|---|---|
| legacy receipt paths may spend card receipts | `policy::peek_tests::request_bound_receipts_are_invisible_to_legacy_receipt_paths` |
| escalation ignores a person's receipt | `approval_scope_tests::a_person_receipt_beats_an_auto_review_escalation_but_not_a_block` |
| no thread filter on card receipts | `oauth::tests::tiers::a_card_receipt_is_spent_only_by_the_thread_whose_call_it_held` |
| find by id instead of exactly one open request | `core::chat_approval::tests::matches_only_the_single_unchanged_card` |
| gateway tier check skipped | `oauth::tests::tiers::needs_approval_holds_then_one_approval_sends_exactly_once` |
| another machine's write counted as person-typed | `chat_approval_host_tests::an_agent_or_remote_write_on_a_ui_task_is_not_person_typed` |

## Web suite note

Full `pnpm --filter @goat2/web test` at `420e4e618b`: 9,340 passed, 16 failed in 8 files. Four of those files pass when
run alone (timeouts under load). The other four (`developerSettings`, `recessedPrecisionGate`, `ProofTimelineCard`,
`liveVoiceV2`) also fail on an exported copy of base `origin/goat2` on this VM, so they are environmental and unrelated.


## C-Gate round-2 verification and the last P1

The round-2 fix verification at `df3e186968` kept one P1 open: thread plus action correlation did not give each of
two identical held calls on one thread its own approval identity. Fixed:

- One live card per identical held action. A hold while an identical card is still open (same thread, account,
  connector, tool, canonical arguments, policy version, bot and offered scopes) returns that card under the same lock
  that would register a new one (`HumanConnectorApprovalStore::reuse_open_or_register`), and a batch never gets the
  same card twice (`taken`). An identical call made while a receipt is unspent spends that receipt, so per thread and
  action there is at most one open card or unspent receipt at a time, and each dispatch spends the receipt of exactly
  the card that held it. A declined card leaves nothing to spend; the next identical call gets a fresh card.
- Tests: `identical_calls_on_one_thread_are_each_sent_only_by_their_own_approval` (two separately approved identical
  calls each send once and each spend only their own request id; a declined card in between sends nothing) and
  `a_batch_of_two_identical_calls_needs_two_separate_approvals`. Red-first: with reuse disabled both fail
  (`tiers.rs:568`, `tiers.rs:638`); restored afterwards.


Follow-up verification at `29d658b449` kept the P1 open on a race: the gateway's receipt lookup and its card
registration were separate steps, so a retry checked just before the person approved the open card could register a
second card while the first card's receipt was still unspent. Fixed:

- `reuse_open_or_register` now also takes `receipt_live` and checks it under the pending-card lock. A decision holds
  that same lock while it issues its receipt and removes its card (`decide_atomic_with_effect`), so under the lock
  either the identical card is still open (reused) or its receipt is visible, and then no card is registered. The
  gateway answers that item with "approved while it was being checked; send it again" (`approvedMeanwhile`) and
  sends nothing. Receipts an earlier item of the same request claimed do not count.
- Test: `approval_scope_tests::a_hold_racing_the_approval_of_its_identical_card_publishes_no_second_card` replays the
  exact interleaving (hold, approve, delayed registration). Red-first: with the locked check removed it fails
  (`approval_scope_tests.rs:779`); restored afterwards.
- `cargo clippy --all-targets -- -D warnings` on the six touched crates found three lane lints (a test builder's
  argument count, the dispatch helper's axum error type, a constant assertion); fixed in the same commit.

## v2 follow-up: general threads and explicit-card boundaries (GOAT2GOAT alignment)

Owner requirement relayed by the lane coordinator, on top of `4a6a73a062` (no rebase), aligned with the full-access
operational approval boundaries in PR #6413 (read from `origin/pull/6413`, its devlog and
`goat2-host-ports::grants::declined_in_run`). Followed as one plan, audit, build, check, done cycle (`$cxc-loop` is
now installed on this VM; single-cycle work, so no roadmap cycle).

Audit (read from code at `4a6a73a062`):

- General threads already reached the same path: the composer (`ThreadColumn.tsx`) serves every thread kind and the host
  check never reads the thread kind; the host tests already ran on a `ThreadKind::User` thread with no bot.
- `request.ask` with `kind: approval` opened a plain `approval` (origin `agent`) that chat could answer. Fixed.
- `project.delete`, `storage.clean` and `machine.decommission` cards name their path in the card context; code-cell
  cards name it in `codeCellApproval.blockedPath`. Computer use cards carry `computerUseApp`; phone waits are
  `handoff`; `handoff.create` secrets are `secret`; a changed SSH host key fails closed before any card.

Changes (`goat2-host-ports/src/core/chat_approval.rs`; host-core only passes the run check in):

- Only engine approvals (origin `engine` or absent) are answerable; an agent's own ask and unknown origins need a tap.
- `EXPLICIT_CARD_PATHS`: `project.delete`, `storage.clean`, `machine.decommission`, `handoff.create`, `request.ask`,
  `ssh.host_add`, `machine.trust` and the changed-host-key marker, matched as a path, a direct tool name
  (`goat_storage_clean`, `mcp__goat__goat_storage_clean`) or a code-cell blocked path. `machine.trust` ("Trust changed
  machine identity?") is included as the machine-identity counterpart of a changed key.
- Any card naming an app computer use excludes (`goat2_host_cua::approvals::is_excluded`).
- `declined_earlier_in_run`: once the person declined any request in a run, every later card of that run needs a tap,
  whatever its title (stricter than a title match, so re-asking under new words cannot collect a typed "yes"). The
  actor reads the thread log for it; an unreadable log also leaves the card for a tap.

Tests: `chat_approval_boundary_tests.rs` (general-thread engine approval answered; deletes and teardown; secrets and
`request.ask`; excluded apps and changed keys; same-run Decline; agent, system, child report, other thread, code cell
and non-owner session refused) and three host tests through the real command path (general thread answers in its run,
after a Decline in the run the next card needs a tap while another run's card is answered, `request.ask` needs a tap).
Red-first: M9 origin allowlist off, M10 explicit paths off, M11 excluded apps off, M12 same-run scan off (ports) and
M13 the actor's same-run wiring off (host) each turned their tests red; files restored. The general-thread tests are
guards: that path already worked at `4a6a73a062`.

Ratchets after the change: `host-core-src-lines` 91,408 / 91,495, `rust-file-lines-over-1000` 134 / 134.

v2 verification at `d1c57dea90` (Linux VM, `CARGO_INCREMENTAL=0`): `cargo test` on the six crates 2,886 passed, 0 failed,
2 ignored; `cargo clippy --all-targets -- -D warnings` on the six crates, `cargo fmt --check`, `check-layers --manifests`,
`pnpm check:ratchets`, `pnpm check:i18n`, `pnpm lint:oxlint`, `apps/web` typecheck and `git diff --check`: exit 0.
Astra 6.3 (`high` / `default`) review of `4a6a73a062..d1c57dea90`: PASS (0 P0 / 0 P1). Fix-forward P2: the actor reads
the whole thread log synchronously for the same-run check; the general-thread host test appends an item-less request
instead of driving a live engine run. P3 carried over: GOAT 1's composer recheck of draft, pending responses and
navigation after the async binding.

## v3: merge of `origin/goat2` and follow-ups

The lane coordinator asked for one merge of `origin/goat2` (no rebase) once #6413 and #6428 landed. Merged
`60ff046810` (includes `1f7c9dba6a` #6413 and `4728dbba17` #6428) in `437322bbd7`:

- `ConnectorApprovalCard.tsx`: Wave 6A's card is the only bordered layer. The external-action card's details and
  arguments now sit in one borderless `data-connector-approval-tray` with a hairline before the arguments, as
  draft-to-send does. Both sides' tests kept in `ConnectorsHubSection.test.tsx`.
- `goat2-contracts` `ROOTS` 408 -> 411 (both sides added roots); `packages/contracts-rs` regenerated with
  `GOAT2_CONTRACTS_BLESS=1`; drift check and all contracts tests pass.

Follow-ups: `b516c88dfd` made `declined_earlier_in_run` call #6413's `grants::run_declined_any_approval` and made the
person-only test cover every canonical key (upstream #6344 added a 36th). The v3 review found the delegation a
regression (P1): #6413's helper counts only requests with an explicit `engine` origin, while the engine's in-turn
approvals are opened with no origin (`goat2-host-core/src/core/actor/engine_events.rs`). The B-12 scan is restored
as a superset (any request opened in the run, any origin) with a test of that producer shape; red check M14: with
only #6413's helper the same-run test fails. #6413's own Decline carry-over has the same gap for origin-less engine
requests (reported to the lane coordinator).
`283062e7cf` moves the request-bound receipt methods to `policy/request_bound.rs` and the peek tests to
`policy_peek_tests.rs`, so `policy.rs` (828 lines) no longer counts toward `rust-file-lines-over-1000` (134 / 134).

Verification at `283062e7cf` (Linux VM, `CARGO_INCREMENTAL=0`, `CARGO_BUILD_JOBS=4`):

- `cargo test --no-fail-fast` on the six crates: 2,908 passed, 6 failed, 2 ignored. The 6 are `goat2-host-mcp` MCP
  catalog tests (`ssh.host_add` description budget, `thread.launch` describe size, `screen.run` schema, three
  registry validations); the same 6 fail on a clean checkout of `60ff046810`. The branch changes no catalog file.
- `cargo clippy --all-targets -- -D warnings` (six crates), `cargo fmt --check`, `check-layers --manifests`,
  `pnpm check:i18n`, `pnpm lint:oxlint`, `apps/web` typecheck, `git diff --check`: exit 0. Targeted Vitest
  (chat approval, composer, fake host, Connectors Hub, tier picker, store): 49 passed.
- `pnpm check:ratchets` exits 1 on upstream's own state. `perf-guards` flags two new upstream sites
  (`goat2-client-cache/src/sibling_store.rs:126`, `apps/mobile/src/native/projectChipIconStore.ts:77`); a clean
  `60ff046810` fails the same way. `host-core-src-lines` is 91,638 / 91,495 on clean `60ff046810` and 91,560 on
  this branch (the branch is 78 lines under upstream); `rust-file-lines-over-1000` 134 / 134.

## v4: protected actions, fail-closed stores, hygiene (verifier CHANGES_REQUESTED at `6fb1a27ff7`)

- P1 protected actions. With the person's own run, Auto review, no receipt and a classifier Allow, a destructive,
  secret, shell or permission tool was let through. `tool_policy::protected_action` now classifies a tool by the
  whole words of its name (split at non-alphanumerics and camelCase) into destructive, secret, shell, permission and
  external or payment, and a verified `destructiveHint` (from the account's and the default slot's tool metadata,
  filled in by the gateway) makes any tool destructive. Under Always allow (the tool's own or a bot's read-only
  allow) and Auto review (the tool's own or the inherited default write tier), a protected action is held
  (`protected_action` reason on the card, 9 locales); a person's receipt sends it once; a classifier Block stays
  final. A read-only verb exempts only the permission, shell and external classes (`list_members`, `get_email`);
  secret reads stay protected. Protected read names classify as writes, so no Always allow is offered or saved.
  Review round found the inherited default skipped read-named tools with a destructive hint (P1); fixed in
  `57e0c93955`. Plain D5 defaults without any tier are unchanged.
- P1 fail-closed stores. The tier and bot-allow stores refuse a damaged file (`store_corrupt`) and use defaults only
  when the file is missing; the connector service then does not open and the gateway refuses connector calls.
- Hygiene. Suppression reasons on three clippy allows, `vi.waitFor` in place of a 5 ms sleep;
  `node scripts/check-discipline.ts 60ff046810 HEAD`: 0 findings. The tool-policy tests moved to
  `tool_policy_tests.rs` (`tool_policy.rs` 818 lines, `policy.rs` 828). `sudo` is not in the word list because the
  OS side-effect ratchet counts that literal.
- Red checks, each restored: M15 hold off, M16 Always-allow name rule off, M17 damaged file read as defaults, M18
  gateway hint wiring off, M15g hold off through the gateway, M19 inherited default ignoring the hint.
- Verification at `57e0c93955` (Linux VM): connectors, host-mcp, host-ws and host-ports `cargo test --no-fail-fast`
  1,335 passed, 6 failed (the six upstream MCP catalog tests); clippy `-D warnings` on the six crates, fmt,
  check-layers, i18n, oxlint, web typecheck: exit 0; targeted Vitest 49 passed. Ratchets: `rust-file-lines-over-1000`
  134 / 134; `host-core-src-lines` 91,560 (upstream 91,638) over its 91,495 ceiling as in v3.
- Astra 6.3 (`high` / `default`): FAIL 1 P1 (inherited default), fixed, PASS. Fix-forward P2: the picker, card scope
  and saved Always allow use name-only eligibility, so a tool protected only by its destructive hint can be offered
  Always allow though every call is still held at dispatch.
- Screenshots: light and dark external-action cards after #6413 (single bordered layer, borderless tray).
