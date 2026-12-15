# Board C04: bot-to-bot board collaboration and internal reply sinks

## Goal
When one bot hands work to another over the board, that work is internal: the receiving bot's run
reaches no person's chat, no connected channel and no personal notes, and a person's message that
runs with it is answered afterwards by its own wake, across restarts. Each bot-to-bot flow passes
a hop cap (4, the board's own limit), ring and crossed-message checks, and an external-boundary
fence that no model can reset. Routine collaboration is steered to `board.*`, `thread.send`
stays the fast path to steer a working child, and the resident prompt does not grow.

## Baseline & Audit Evidence
- Baseline: `goat2_board_w2_wiring` at `c39c5a1fe4` (PR #6088, with Wave 1 B3 PR #6075).
- Observed: B3 left the board lane its hand-off contract: an internal dispatch calls
  `guards::reply_sink::mark_input(.., ExecutionOrigin::InternalBoard)` before the input is
  sent, and fails closed when the mark cannot be stored (B3 devlog `2026-12-15-bot-dispatch-safety.md`).
- Observed: the actor assigns input ids on accept (`crates/goat2-host-core/src/core/actor/accept.rs`,
  `InputId::new(new_id("in"))`), so a sender cannot know the id before sending, and
  `actor/**` is outside this lane.
- Observed: `InputAccepted` is appended and published (`Host::publish` runs the bot
  `observed` hook synchronously) before `begin_run`/`steer` call `inputs_bound`.
- Observed: `goat2_board::limits::MAX_AUTO_HOPS` is 4; `goat2-host-ports` does not re-export
  `limits` (its `board/mod.rs` is outside this lane).
- Observed: prompt-budget ratchet at baseline: 15,124 B of 15,129 B
  (`scripts/lib/ratchets-prompt-budget.ts` measured directly).

## Decisions
- **Request marks.** `reply_sink::mark_request(host, thread, clientRequestId, origin)` stores
  the mark under the send's idempotency key before the send; the guards' `observe_inputs` hook
  moves it onto the accepted input before any run can bind it; `unmark_request` removes it when
  nothing was sent; host start resolves a mark whose input was accepted just before a stop by
  reading only that thread's log. Same file and limits as B3's input marks.
- **Flows** (`crates/goat2-host-bot/src/bot/board_collab.rs`): a durable ledger
  (`<dataDir>/bot-board-flows.json`, at most 256 flows, 64 hops each, 24 h idle TTL). A run's
  place in a flow comes from the delivery it carries (bound when it takes the input), never from
  model text or arguments, so no model can reset a count. Checks per hop: hop > 4 refuses and stops
  the flow for good (`board_hop_limit_exceeded`; a person's new message starts a new flow); a
  target that already handed work along the sender's chain and is not the bot that sent it the
  work is a ring (`board_ring_detected`); a target whose message to the sender in the same flow is
  still untaken crosses (`board_crossed_message`, first message wins, other flows untouched);
  once an external-boundary bot takes part the flow never reaches an owner bot
  (`board_external_boundary`).
- **Participants** are conversation threads of kind `Bot` resolved through
  `resolve_owning_bot` (session, tabs and a bot's external channel conversations; never
  workers). A bot's own threads are not a hand-off.
- **Wiring.** `thread_send.rs` calls `board_collab::prepare` after the capability and
  runtime-mode checks and before attachment upload; it applies when the sending run is internal
  or carries a flow (B3: a person's run sending to a bot stays unmarked). `Prepared` reverts the
  hop and the mark on drop unless `sent()` was called, so every early return fails closed. A
  board delivery calls `prepare(.., board: true)` (or `mark_request` directly for a root
  delivery) the same way. `thread_actions.rs` refuses `user.send` from an internal run with
  `internal_board_run`. `goat2-host-mcp-dispatch` now depends on `goat2-host-bot` (layer 7
  on 6, as the split ADR section 5 lays out).
- **Roots and lost flows.** A board delivery opens its flow with `board_collab::open_root`
  (hop 0, stored and marked before the send); the run that takes it is the root. An internal
  run that carries no flow the host knows (aged out, evicted or never recorded) hands nothing on
  (`board_flow_unknown`), so no count restarts at 1. An unreadable ledger stays on disk as it is
  and every hand-off is refused until it is repaired. Host start re-reads inputs accepted just
  before a stop and takes back hops (and marks) whose input never arrived.
- **Own conversations and channels.** An internal run never messages another conversation of
  its own bot (`board_own_conversation`: a channel conversation would carry the work out), and
  Discord, Telegram and Slack tools refuse an internal run (`internal_board_run`, gated on
  `DeliveryTarget::ExternalChannel` in `channel_tools.rs` and `slack.rs`).
- **Brief.** Up to three of the bot's newest flows join "Open work" as
  `- board: exchange with <bots> (hop h/4, n on the way)`, read from the ledger only.
- **Prompts.** `instructions.rs`: the messaging rule becomes Board first when `board.post` is
  listed (routine worker/peer handoffs via `board.*`, `urgent`/`emergency` escalate at once,
  `thread.send` only steers a busy child now); offset by tightening the bot proposal rules, the
  discipline lead, the artifacts sentence and the Antigravity note. `bot/prompts.rs`: the
  direct-delivery sentence now names the internal exception, and the promoted-wait rule is
  shorter. The pinned `SESSION_RULES` fingerprint moves, so live bot sessions rotate once.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_board_w2_c04_bot` | W2 C04-Bot lane | bot-to-bot board flows, request marks, prompt replacement | see PR (2026-12-15) |

## Verification Proofs
Filled in below from runs on the branch head.

## Review
- Round 1 (gpt-6.1-terra high, on `7f01448abe`): FAIL. P1 channel tools ignored the internal
  sink; P1 an evicted or unrecorded flow restarted at hop 1; P1 crash window between accept and
  record; P1 an unreadable ledger was overwritten; P2 an internal run could message its own bot's
  channel conversation: all fixed as above, each with a test. P1 "no production board delivery
  calls prepare": board-post delivery into member threads is the actor-wake lane's (C03); this
  lane ships its entry point (`open_root`, `prepare(.., board: true)`) and the e2e tests drive
  it the way that delivery will (Open Gaps 1). Note from the reviewer: thread.send keeps the
  interaction-mode ceiling check in the actor (`InteractionModeEscalationDenied`).

## Open Gaps
1. Board delivery wiring (who sends a board post into a member bot's thread) belongs to the actor
   wake lane: it calls `board_collab::prepare(.., board: true)` or `reply_sink::mark_request`
   before its send, as the integration tests do.
2. The host's steer frame still tells a steered run to answer a person's message with
   `goat_send_to_user`; in an internal run that call is refused (with a message that says GOAT
   wakes the bot afterwards). Adjusting the frame text is host-core actor work outside this lane.
3. A worker started by an internal run reports back into a new run of its bot that is not
   internal (B3 behavior); internal work should keep its workers' reports internal.
