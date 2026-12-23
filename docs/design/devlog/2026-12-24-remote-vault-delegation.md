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
4. **A person approves on the owner.** Only a tap on a connection to the owner itself counts (its window, its web session,
   or a phone paired with it). The asker could forge a tap that it passes on, so such a request goes through the automatic
   gate instead, which refuses today. The card then says to approve on the owner, where the same request is shown.
5. **Automatic gate**: fence enforced on both machines, pen lock on, the item allows it, and the delivery is a browser fill.
   Every fact is false unless proven. No session reports an enforced fence before SV-6B, so the gate always refuses in this change.
6. **Only a request for one value** (`kind: secret`, a site, no file) can be transferred. A Vault item has no user name, so
   a login would be half filled. For a login the card offers "run there" and typing.
7. **The existing intake is reused.** The owner acts as the sending device: it opens an offer on the asker, checks it
   against the asker's Pen node id from the handshake, seals and sends. The asker's one-time ledger, revoke gate, one-use
   ref and expiry apply unchanged. The asker stores no Vault item.
8. **"Run there" closes the request** and tells the waiting agent, as the result of its own call, which machine to start a
   child task on. The owner's own Vault rules decide there.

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
| 9 | host | result of handoff.create after "run there" | goat2-host-core/src/core/tool_access.rs |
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

## Status

- P: this plan.
