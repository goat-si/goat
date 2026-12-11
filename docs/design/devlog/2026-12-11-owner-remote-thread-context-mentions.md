# Owner @mentions on remote-launched threads

## Goal

A person's own composer `@mention` (`contextRecords`) typed into a thread that another of their
linked machines launched is delivered to that thread, instead of failing with
"Not sent · This thread cannot receive personal context." Restricted, untrusted and non-person
paths keep failing closed.

## Baseline & Audit Evidence

Baseline `origin/goat2` 115562beec (2026-12-11).

- Reported (owner, 2026-12-11): a steer with a thread mention pill into a thread launched from
  another linked machine showed the refusal above.
- Inferred from code at 115562beec:
  - `crates/goat2-host-core/src/core/actor/accept.rs:491` refuses any input with records when
    `effective_thread_capabilities(..).context_awareness` is false.
  - `crates/goat2-host-core/src/bot/capabilities.rs:280` (`spawn_ceiling`) stores
    `NO_PERSONAL_CAPABILITIES` on every remote launch and `:373` (`thread_capabilities`) treats
    `launched_by.environment_id` as an external boundary, so every remote-launched thread
    refuses every record, including the person's own.
  - Delivery is gated on the same bit in `core/actor/started.rs:846` (prompt block and remote
    thread resolution), `core/actor/steer.rs:94` (steer screen hints) and
    `core/actor/begin_run_helpers.rs:295` (run screen hints).
  - The launch wire carried no launcher provenance: the sender's
    `requires_remote_session_capabilities` (`mcp/remote_dispatch/ui_start.rs:490`) only decided
    whether the peer must enforce a restricted surface.
  - Records only enter through a person's UI frames (`send_input`/`start_thread`); a relayed
    send from another machine's window arrives as `InputSource::User` (ui_thread_control).
  - CUA app admission from mentions requires `launched_by.is_none()`
    (`goat2-host-cua` `desk_log/provenance.rs:258`), so accepting records here does not widen app
    access.

## Decisions

- Invariant (code comments in `bot/capabilities.rs` `remote_launch_is_the_only_context_boundary`
  and `core/actor.rs` `ContextRecordGate`): a thread without context awareness takes composer
  records only from a person's own message (`InputSource::User`, `createdBy` none or user, no
  sender thread, not MCP), and only when
  1. the thread itself was launched by another machine,
  2. that machine vouched `personalOrigin` for the launch, and only an owner-trusted full peer
     (`ControlThreads`) may vouch: the receiver drops the flag from narrower roles (Worker),
  3. the live capability walk, skipping only that launch edge and the ceiling the launch forced,
     still gives `context_awareness` with no external boundary (Slack prefixes and unlinked
     senders, bot trust origin and capabilities, missing cards, every other ancestor and ceiling).
- The sender vouches only when `requires_remote_session_capabilities` is false for the caller
  thread at the start of the launch and again on the live card right before the frame is built
  (a person's top-level thread with every personal capability and no requested restriction).
  Bots, workers, side chats, forks, launched threads, outside MCP clients and requests below
  personal capabilities never vouch. The live check and the send run under the memory service's
  capability send fence (read side, held until the peer answers); bot capability, memory and
  ceiling changes take it exclusively (`send_fence_pause`), so no restriction lands between the
  check and the frame. Only a vouching launch takes the fence.
- Wire: new handshake capability `remote_dispatch.personal_origin/1` and optional
  `launch_thread.personalOrigin` (omitted when false, sent only to peers that advertise it).
  Stored on `RemoteOriginBinding.personalOrigin` (default false) and folded into the keyed-launch
  fingerprint. Threads launched before this ships, by older peers or from restricted origins keep
  refusing; this includes the thread in the owner's report (it has no vouched binding).
- Agent-facing capabilities (`effective_thread_capabilities`: memory, history, skills, vaults,
  context awareness) are unchanged. A worker or side chat under a remote-launched thread keeps its
  inherited ceiling and still refuses.
- Why provenance over a receiver-only rule: review r1 (Codex `gpt-6.1-terra`, high) found that a
  receiver-only rule would let a restricted launcher (organization bot, `contextAwareness: false`)
  receive a person's mentioned content through its launched thread. Review r2 found that a Worker
  peer could vouch falsely and that the sender's check could be stale; the Worker case was fixed
  by the `ControlThreads` check, and the stale check first by a live recheck, then (fix check:
  a change could still land between recheck and send) by holding the capability send fence.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-owner-context-mention` | owner-approved fix thread | host-core gate, peer wire flag, tests | see PR (2026-12-11) |

## Verification Proofs

- RED on 115562beec plus the new tests only: `cargo test -p goat2-host-core --lib
  owner_context_mentions_tests` -> the follow-up and steer tests failed with "This thread cannot
  receive personal context."; the negative tests passed.
- GREEN: the same tests pass after the fix (follow-up prompt carries the `<context kind="thread">`
  line, the steer text carries it, run and steer screen hints bind the tab mention).
- Two-host test `cargo test -p goat2-host --test remote_dispatch_pen2
  a_persons_mention_reaches_a_remote_launch_only_from_an_unrestricted_origin`: a launch from a
  personal thread accepts the mention; a launch with `contextAwareness: false` and a launch from a
  Worker-role peer refuse it; while a capability change holds the send fence, a launch without the
  vouch completes and a vouching launch waits until the change is stored.
- Wire test `goat2-host-peer` `launch_thread_personal_origin_is_optional_false_by_default_and_advertised`.
- Suites, `cargo fmt --all --check`, `cargo clippy -D warnings` on the touched crates,
  `node scripts/check-discipline.ts` and `pnpm check:ratchets`: results in the PR description.

## Open Gaps

- Threads launched before both machines run this change never accept the person's mentions; the
  person can relaunch from their own thread, or paste the text.
- A thread mention without `machine` resolves as a local thread on the receiving host; a mention of
  a thread that lives on the sender's machine gives the agent its id and title only.
