# Reading and messaging another thread, here and on another machine

Owner 2026-12-04 (19:15 KST): any thread must be able to message and read any other thread, on its own machine or on
another Pen machine, with GOAT 1's rule. This page compares the two and records what lane
`goat2_cross_thread_messaging` changed. GOAT 1 refs are at `origin/dev` `9a305e95e5b` (newer than this folder's pin;
written as v1 `path:line`). GOAT 2 refs are at this lane's head on `goat2` `001c234d4`.

## GOAT 1's rule

On its own machine GOAT 1 decides by operation, never by parentage:

- **read / status**: any thread that exists and is not deleted (v1 `apps/server/src/mcp/OrchestratorMcpService.ts:706-737`
  `loadReadableThread`, `:3604-3612` `threadStatus`). No child check, no live-run check.
- **send** (`sendToThread`, v1 `apps/server/src/mcp/OrchestratorMcpService.ts:3453-3458`): any thread of the environment
  (`loadScopedThread`, `:642-657`); a thread caller writing to another thread must hold a live run
  (`assertLiveCallerForOtherThread`, `:660-668`); the target's runtime mode may not be above the caller's
  (`resolveRuntimeMode`, `:410-421`, `runtime_mode_escalation_denied`) and its interaction mode not broader
  (`resolveInteractionMode`, `:445-459`; a Plan caller may send only to a Plan target). The check runs for every send,
  the caller's own children included. An outside client's limits are its credential's ceiling; a forwarded
  permission-profile ceiling is enforced too (`:3472-3489`). A `remoteSender` label is accepted only from an outside
  caller naming another environment and never feeds permissions (v1 `apps/server/src/mcp/remoteSender.ts:54-66`).
- **interrupt**: the same gates as send, any thread (v1 `apps/server/src/mcp/OrchestratorMcpService.ts:3635-3639`).
  GOAT 1 has no separate `thread.stop`; a stop is an interrupt.

Across machines GOAT 1 forwards the call to the other machine's own tool and lets that machine decide:

- The caller's machine calls `goat_thread_send`, `goat_thread_read` or `goat_thread_interrupt` there
  (v1 `apps/server/src/mcp/HostThreadsMcpService.ts:784-925`, `:507-530`, `:927-938`) through `onHost` / `call`
  (`:334-402`), "as an outside client whose ceiling is the caller's runtime mode"
  (v1 `apps/server/src/sshRemote/SshRemoteDispatch.ts:330-338`). Before sending, `HostToolAuthorization.authorize`
  checks that the caller's run is live, for reads too, and that a write comes from a caller in default interaction mode
  (v1 `apps/server/src/mcp/HostToolAuthorization.ts:17-33`); it runs again right before the request, so a caller whose
  mode changed sends nothing (`caller_changed`, v1 `apps/server/src/sshRemote/SshRemoteDispatch.ts:1775-1790`). A
  machine too old to apply the ceiling takes no writes (`:1807-1811`).
- The receiving machine then runs its local rule above with that ceiling: any of its threads, no launcher check.
- Trust: an SSH host needs no grant beyond being a configured, reachable host. A linked host carries an access level:
  a read-only link takes no writes, and a caller below the link's access is refused
  (`linkWriteRefusal`, v1 `apps/server/src/linkedHosts/LinkedHosts.ts:111-120`).

## GOAT 2, before and after this lane

| Operation | GOAT 1 | GOAT 2 at `001c234d4` | After this lane |
|---|---|---|---|
| local read, status, wait | any thread | any thread (lane MCP-T3 S1; `crates/goat2-host-core/src/core/mcp_ops.rs:802`) | unchanged |
| local send to a thread the caller did not start | any, live caller, mode gates | any; live caller (`fence`, `mcp_ops.rs:547`); runtime mode checked by the target's actor (`crates/goat2-host-core/src/core/actor.rs` `accept_with_ceiling`); Plan callers refused | unchanged |
| local send to the caller's own child or launch | mode gates apply; archived targets refused | **no runtime-mode or archived check** (plain `Msg::Input`) | both checked on the current card before a child round is registered; the actor rechecks under the card's lock (`thread_send` `caller_ceiling` in `crates/goat2-host-core/src/core/mcp_ops.rs`) |
| remote send, caller did not launch the target | target machine's rule with the caller's ceiling | full peer: any thread within the caller's mode, a frame with no mode counts as approval-required (`crates/goat2-host-core/src/mcp/remote_dispatch.rs` `handle_remote_send`); worker and voter members refused | unchanged; now covered by a two-host test |
| remote send to a machine that cannot apply the caller's mode | refused (v1 `apps/server/src/sshRemote/SshRemoteDispatch.ts:1807-1811`) | refused, **except** to a thread the caller launched there, which went out with no caller mode | refused for every target (`thread_send_remote`) |
| caller narrowed or stopped while a remote send connects | refused, `caller_changed` (v1 `apps/server/src/sshRemote/SshRemoteDispatch.ts:1775-1790`) | **not rechecked**: live run and mode were read once before the handshake | live run, runtime mode and Plan mode read again after the handshake, right before the frame leaves; a narrowed caller or one now in Plan mode answers `caller_changed` |
| remote read | any thread | full peer: any thread; worker and voter: launched threads only (`remote_dispatch.rs:5647`) | unchanged |
| remote status | any thread | **launcher only**, no live-run check on the caller | full peer: any thread; worker and voter: launched threads only; the caller's run must be live (`remote_dispatch.rs:3494`, `:5695`) |
| remote wait | supported | `not_supported` | unchanged in this lane; supported since (`thread_wait_remote`) |
| local and remote interrupt, stop | interrupt: any thread with the send gates | parent or launcher only (`mcp_ops.rs:5563`, `:5641`; `remote_dispatch.rs:5730`, `:5771`) | unchanged: not asked; a separate decision |

**Peer trust.** GOAT 2's `PeerCapability::RemoteThreads` is true for every full peer (`PeerRole::Peer`, the default role)
that is a mesh member and not revoked, and false for worker, voter and phone members
(`crates/goat2-host-peer/src/access.rs:252-330`). For a full peer the check is therefore membership only, which matches
GOAT 1's "a host you can reach"; nothing needed dropping. The check stays as the limit on worker members, the nearest
GOAT 1 equivalent being a read-only link.

Remaining gap, kept: an idle child's new round is registered in the parent's log before the child's actor admits the
input. Every check that can be made on the card runs first, but a refusal the actor gives after that (a person archives
the child or raises its mode in the same instant, a disk refusal) still leaves the registered round without an input.
This ordering predates the lane; making the two writes one transaction is a separate change.

## Deliberate differences kept

- A thread in Plan mode cannot send at all (`crates/goat2-host-mcp/src/mcp/mod.rs:2539-2557`); GOAT 1 lets a Plan caller
  send to a Plan target. Stricter, already decided in lane MCP-T3.
- A thread cannot send to itself (`mcp_ops.rs:4616`); GOAT 1 accepts it.
- Another thread's message never undoes a person's Stop; only the parent, launcher or a person does
  (`actor.rs:2796`; GOAT 1 refuses agent sends to a stopped thread, v1 `apps/server/src/orchestration-v2/ThreadManagementService.ts:1262-1263`).
- Interrupt and stop stay with the parent or launcher, locally and remotely.
- GOAT 2 has no permission profiles, so GOAT 1's `threads.launch` / `threads.remote` profile admissions
  (v1 `apps/server/src/mcp/OrchestratorMcpService.ts:1664-1688`) have no counterpart.

## What agents are told

`goat_describe` for `thread.send`, `thread.read` and `thread.status` (`crates/goat2-host-mcp-catalog/src/registry.json`,
`crates/goat2-host-mcp-catalog/src/catalog/remote_dispatch.json`), the bundled guide `bundled/threads-and-tasks.md`
(`crates/goat2-host-ports/src/mcp/docs.rs`) and the orchestration rule "Messaging" (`crates/goat2-host-core/src/core/instructions.rs`)
now say: any other thread, here or with `host` on another machine, not only children or launches; refused above the
caller's runtime mode; a stopped thread takes messages only from its parent or launcher or the person; worker members
reach only what they launched; interrupt and stop stay with the parent or launcher. The
`thread.read` guide had said that `thread.send` stays with the parent or launcher, which was wrong.

## Tests

- `crates/goat2-host/tests/remote_dispatch_pen2.rs`
  `a_thread_messages_reads_and_checks_a_thread_it_did_not_launch_on_another_machine`: a thread on machine B that launched
  nothing on A sends to, reads and checks the status of a person's thread on A; a narrower caller is refused the send
  but may read; a worker member is refused all three. Red before the fix at the status call (`not_authorized`).
- `crates/goat2-host/tests/remote_dispatch_pen2.rs` `a_caller_whose_mode_drops_during_the_peer_handshake_sends_nothing` and
  `a_caller_that_turns_to_plan_mode_during_the_peer_handshake_sends_nothing` (`caller_changed`, nothing reaches the
  other machine) and the older-peer block in
  `mixed_version_peer_without_lineage_capability_receives_strict_v1_launch_frame` (the launcher's own send to an old peer
  is refused before a frame leaves). All three red before the fix.
- `crates/goat2-host/tests/core_behaviour/cross_thread.rs`
  `a_parent_cannot_message_its_own_child_after_a_person_raised_the_child_above_it` and
  `a_parent_cannot_message_its_archived_child_and_registers_no_round`: refused with no new child round; the first is
  accepted again once the child is back at the parent's mode. Both red before the fix.
- Local any-to-any send was already covered: `a_thread_sends_to_an_unrelated_local_thread_under_its_own_name` and
  `a_thread_cannot_message_an_archived_thread_or_one_with_broader_runtime_mode` in the same file.
