# Vault items on other machines (SV-7)

## Goal

A task on one machine can need a login or key that is saved on another. GOAT says where it is saved, and offers three ways
on: run the step on that machine, send the value once, or type it. Vault values are never copied or synced between machines.

Base: goat2 `3c7479401e`. Class C4 (secrets, peer protocol, public contracts).

Names used here: the **owner** has the Vault item, the **asker** runs the task that needs it.

## Decisions

1. **Asked when needed, never published in bulk.** The asker sends one canonical origin to each linked full peer and gets
   the matching items' metadata. Nothing is cached, so a removed item disappears at once. A machine that does not answer is
   reported as not reached, never as "has nothing".
2. **Metadata has eight fields**: itemId, label, canonicalOrigin, kind, hostId, hostName, updatedAt,
   allowCrossMachineAutoTransfer. The type is closed in both directions. The free-text description is left out, because
   people write user names in it. The asker takes hostId and hostName from the Pen handshake and ignores the ones sent.
3. **Exact site only**, by the rule of `resolve_for_origin`: an item without a domain never matches.
4. **A person approves on the owner.** A tap counts only when it arrives at the owner itself, from the window of that
   computer or from a phone that is in its list and may operate it. A temporary web session is read-only, and the owner
   cannot place other browsers, so both are refused. The asker could forge a tap that it passes on, so such a request goes
   through the automatic gate instead, which refuses today. The card then says to approve on the owner, where the same
   request is shown.
5. **Automatic gate**: fence enforced on both machines, pen lock on, the item allows it, and the delivery is a browser fill.
   Every fact is false unless proven. No session reports an enforced fence before SV-6B, so the gate always refuses in this change.
6. **Only a request for one value** (`kind: secret`, a site, no file) can be transferred. A Vault item has no user name, so
   a login would be half filled. For a login the card offers "run there" and typing.
7. **The existing intake is reused.** The owner acts as the sending device: it opens an offer on the asker, checks it
   against `PeerRpcClient.peer_node_id` (the Pen node id the handshake proved, never the device id from the hello), reads
   its Vault only then, seals and sends on the same connection. The asker's one-time ledger applies unchanged.
8. **A transferred value never reaches the asker's disk.** An ordinary answer waits in an owner-only file for up to 24
   hours. A transferred one stays in memory, works only in the asking thread, and is wiped after its one use, at the end
   of the run, after 10 minutes, or with the process. It has its own scope in the revoke gate, so a break in the link to
   the owner blocks this value and no other secret of the project.
9. **"Run there" closes the request** as `decided` with `optionId: run_there:<device id>` and no item name. The waiting
   agent, or a later call with the same key, gets the machine and how to start a child task on it. The owner's own Vault
   rules decide there.
10. **Every sending is recorded on the owner** in the remote audit log: the other machine, its thread, who approved and
    the outcome.
11. **A thread that may not use personal vaults is offered nothing and gets nothing**, the same rule as for saved items of
    its own machine (#7196). The asker checks it before it looks, and again before it opens a transferred value.
12. **Item names are shown only on the person's own devices**, the window of a computer or a phone paired with it, as for
    saved items (#7196). A temporary web session or a browser that the host cannot place gets a refusal.

## Wiring

| # | Layer | Piece | Where |
|---|---|---|---|
| 1 | contract | RemoteVaultItem, RemoteVaultReply, RemoteVaultAction | goat2-contracts/src/remote_vault.rs |
| 2 | contract | client frame remote_vault (locate, run_there, transfer_once) and its CommandValue field | goat2-contracts/src/subscribe |
| 3 | contract | ManagedSecretEntry.allowCrossMachineAutoTransfer, default false | goat2-contracts/src/secret.rs |
| 4 | logic | items_for_origin beside resolve_for_origin | goat2-host-secrets/src/vault.rs |
| 5 | logic | verify offer, resolve, seal; automatic gate | goat2-host-mesh/src/remote_vault |
| 6 | peer | PeerRpcBody::VaultPeer {locate, transfer_once}, capability remote_vault/1, full peers only, audit row | goat2-host-peer |
| 7 | host | peer handler, fan-out, transfer round trips | goat2-host-core/src/mcp/remote_dispatch/remote_vault.rs |
| 8 | host | person command through the sealed-sender entry | goat2-host-core/src/core/commands/remote_vault.rs |
| 9 | host | result of handoff.create after "run there"; values kept in memory | goat2-host-core/src/core/tool_access.rs, goat2-host-secrets/src/requests/held.rs |
| 10 | agent | secret.locate_peer_vault with delegation guide | goat2-host-mcp-catalog, goat2-host-mcp-dispatch |
| 11 | client | reader and presentation shared by the web | packages/goat2-client/src/secrets |
| 12 | web | RemoteVaultLocationBanner.tsx, hook in SecretRequestCard.tsx | apps/web/src/secrets |
| 13 | iOS | RemoteVaultLocationBanner.swift, hook in SecretRequestSheet.swift | apps/mobile-ios |
| 14 | Android | RemoteVaultLocationBanner.kt, hook in SecretRequestSheet.kt | apps/mobile-android |
| 15 | proof | canary: no secret in any peer frame but the envelope; two-host test; scripts/secret-access.tsv row | tests, scripts |

## Tests that must fail first

- The metadata type refuses an extra field, and a Vault with a canary value, description and other sites leaks none of them.
- An item without a domain, on another port, a subdomain or http never matches.
- An offer from another node, for another request, site, kind or delivery, or expired, is refused before the Vault is read.
- Each automatic fact alone turned off refuses. A tap passed on by the asker does not count as a person.
- Two hosts: transfer fills the request once, a second transfer is refused, and the asker's Vault stays empty.
- A worker peer, an outside client and a thread without Vault access can neither locate nor transfer.

## Limits that stay

- A full peer can already list a Vault's metadata with `list_secrets`, descriptions included. The eight fields keep a
  site's lookup small. They are no boundary against a full peer that was taken over.
- The window of a computer proves itself with the UI token, which a process of the same user can read. An agent with full
  access on the owner could forge the tap until sessions run behind the fence (SV-6B).
- The asker states its own fence and pen lock. SV-6B needs a proof the owner can check before the automatic gate opens.
- Nothing sets `allowCrossMachineAutoTransfer` yet. The switch comes with SV-6B and must only work in the owner's window.
- After a value was filled into a page or read by an agent it cannot be taken back.

## Status

- P: plan at `ab3a1d3eab`.
- A, round 1 (independent, Opus 5.6): **FAIL** with 1 P1, 8 P2 and 2 P3. The P1 was the value that waited on the asker's
  disk for up to 24 hours. Decisions 4 and 7 to 10 and the list of limits answer the findings. A limit on lookups per peer
  was not added, because the same peers can read the whole list.
- A, round 2 (same reviewer, at `ad7b3c407b`): **PASS**, no P0 or P1, 2 P2 and 5 P3. All seven are fixed:
  - A name whose value was used or ran out stays known without the value, so a late write fails and cannot reach the disk.
  - Once the envelope is on its way, only a refusal that proves it stayed unopened is reported as such. Everything else is
    `unknown_outcome`, and the audit row keeps the original reason.
  - The value is held under the answer lock, holds are counted, and two more ways a run can end wipe it.
  - The owner sends only to a full peer, and only when its Pen identity file matches the running Pen session.
- B: built as planned. The logic is in `goat2-host-mesh/src/remote_vault` (`host.rs`, `peer.rs`, `send.rs`), and goat2-host-core
  only implements the `VaultHost` trait (rows 7 and 8 of the table), so it stays under its line limit. The whole web card
  of a secret request is now a deferred surface, which takes about 12 kB (gzip) out of the first frame.
  `runs_off_the_command_lock` and `secret_request_command_error` moved out of goat2-host-core unchanged, to make room.
- C, on macOS:
  - Two hosts (`goat2-host --test remote_thread_view -- remote_vault sealed_answers`): 13 pass. On the loaded Mac
    (load 40 to 150) the 10 second limit in their shared setup often ran out before the tested code started. With that limit
    raised to 90 seconds locally, not committed, all 13 passed twice in a row, and all 17 passed
    after the merge with #7196.
  - `goat2-host-secrets` 296, `goat2-host-peer` 92, `goat2-host-mesh` (remote_vault, secret_intake) 36, generated contracts 7,
    `mcp_control_extended` 13. Clippy with warnings denied is clean for the changed crates and their tests.
  - `@goat2/client` 3730, web secrets and dock 68, the secret cards in a browser, iOS RemoteVaultTests 6, Android secrets 109.
  - `disk_read_is_rechecked_after_waiting_for_a_start_slot` (admission) failed in some runs on the loaded machine. It covers
    disk checks at start, which this change does not touch. Whether it also fails on the base was not checked.
- `NOT RUN:` two real machines over Pen, the banner in a paired phone app, Linux and Windows, a full workspace test.
