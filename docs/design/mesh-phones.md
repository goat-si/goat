# Phones over Pen: host side (R-D design note, for review)

Status: proposal for lane E (host), lane C (contract), R-E (desktop UI), M-0/M-A (phone) and the owner. Nothing here is
built yet. PRD: goat2-design prd-src/part9/connection.md (proposal 2026-11-29): a phone is a goat2 service client, not
a mesh member; it pairs once by QR from Settings > Machines > Add phone and later dials only the machine the person opens.

## What GOAT 1 does here, and what it does not

- v1 phones see machines through one hub (hub proxy: apps/mobile/src/features/connection/connectHubIntent.ts:18-35,
  packages/client-runtime/src/connection/hubProxySocket.ts:17,48 @ 916b5ccc1b2). GOAT 2 drops the hub (Part 9).
- v1 Pen already has the pieces a phone path needs: the registration ops service.clients / service.invite /
  service.invite.cancel (apps/pen/internal/daemon/clientops.go), the service-pair handshake, phone slots, and the
  phone side of pairing (packages/pen-protocol/src/client/pairing.ts:145 decodePairQr, pairingFlow.ts: POST
  /api/pen/pair, GET /api/pen/pair/result, 202/200/204/409, Checking probes 30 s for 10 min).
- v1's host never used them: git grep at 916b5ccc1b2 finds service.invite and /api/pen/pair only in apps/pen and
  packages/pen-protocol. So the host side below is new, built to the v1 phone side that already exists and is tested.

## Pen facts this builds on (goat2 pen/, CONTRACT.md "Ops on the registration", "Identity line forms", "Phone slots")

- The registration holder (this host, service goat2) owns the client list: service.clients {gen, clients:[{id,
  noisePub}]}, at most 8 clients; a list that drops a key closes that key's sessions 4401 before it answers.
- Invites: service.invite {id, psk 32 bytes, expiresAt at most 10 min ahead}, at most 4 message 1s each, burned at
  key confirmation; service.invite.cancel {id}.
- A delivered stream's line 3 has three forms: caller (member), client {id, noisePub}, pairing {invite, noisePub,
  sas}. goat2-mesh pen/proof.rs accepts only the caller form today.
- Phone slots (8 per relay, 12 per node, 4 per phone key) are enforced by the node.
- The daemon admits clients only on the registration named in clientsService: "goat" until R-A slice 9
  (goat2_pen2 db3496eb246) makes it "goat2".

## Host design

1. Delivery forms (goat2-mesh, small slice). ServiceIdentity becomes Member | Client {id, noise_pub} | Pairing
   {invite, noise_pub, sas}, each parsed exactly as the contract says (one of the three keys, same MAC, same caps).
   The listener routes by form: Member to the peer router (unchanged, read-only cards), Client to the phone router,
   Pairing to the pairing handler. Per-node caps stay; a client's cap key is its client id.
2. Phone store: <data dir>/mesh/phones.json, {gen, phones:[{id, noisePub, name, platform, pairedAt}]}, at most 8
   (the Pen cap), written atomically; a file that does not parse is moved aside and never overwritten, an unwritable
   change is not made (the S16 bindings rules). On every Pen service run the host sends service.clients with the
   stored list and a gen above every gen it sent before (gen persisted). id: host-made, Pen id alphabet.
3. Invite ("Add phone"): a UI command creates one invite (id, 32-byte psk, 10 min), sends service.invite, and
   answers with the QR text in v1's pair QR format (decodePairQr: version, node id, server key, one or two relays
   from the compiled allowlist, expiry; secret = psk). One live invite per host: a new one cancels the old. The QR
   text carries a secret: never logged, never in a thread log, not an MCP entry, only on the local UI socket.
4. Pairing (the pairing stream, HTTP/1.1 as v1 pairingFlow.ts:62-90 expects):
   - POST /api/pen/pair {name, platform, appVersion, replacesDeviceId?} answers 202 at once and raises a host-only
     pending pairing for the desktop: the six-digit code from the handshake sas (pairing.ts pairingCode, same function
     both sides), the phone's name and platform (display only, never keyed on).
   - The person compares the code with the phone and accepts or declines on the desktop. Accept: add the key to the
     store (replacing replacesDeviceId if it is a listed phone), send service.clients, then answer GET
     /api/pen/pair/result 200 {deviceId, environmentId (this machine's device id), label (this machine's name)}.
     Decline or invite gone: 409 {reason} with fixed text. No decision within the 25 s hold: 204, the phone polls again.
   - A pairing stream ends with its registration (Pen closes it 4401); a pending pairing then expires with its invite.
5. Phone router: a separate axum Router like the S13 peer router, fed only Client deliveries, never mounted on a TCP
   listener and never accepting the UI token. It speaks the UI wire (ClientFrame/HostFrame as on /ws, no mesh_hello)
   through one decision point, phone_may(client_id, frame kind), so R-H / Part 10 can add per-phone rules later.
   Proposed default (owner to confirm): everything the local UI may do except this host's identity and pairing
   controls (Add phone, Remove phone, forget_machine, trust_machine, host settings that change Pen or the mesh).
   Removing a phone closes its open streams at once (same CloseOnDrop pattern as S14). The UI Tx caps and in-place
   overflow catch-up apply unchanged; at most 4 streams per phone id (Part 9: a phone keeps at most 4 lines).
6. Remove phone: drop the key from the store, send service.clients (Pen closes its sessions 4401 before it answers),
   close its phone-router streams. Lost-phone revoke is this command.

## Contract (lane C, one slice, all absent-only and closed, not_available passing on a host without Pen)

- ClientFrame create_phone_invite {reqId, clientRequestId} -> result {qr, expiresAt}; refused on any non-UI socket.
- HostFrame phone_pairing {pairingId, code, name, platform, expiresAt} on the local UI socket only, and
  phone_pairing_ended {pairingId, outcome: accepted | declined | expired}.
- ClientFrame answer_phone_pairing {reqId, clientRequestId, pairingId, accept}.
- ClientFrame remove_phone {reqId, clientRequestId, phoneId}; the phone list on FleetSnapshot (role phone already
  exists in R-C1's member roles) or as a list command: lane C's call.

## Slices (R-D, each reviewed under PART1 "Fast merge")

1. goat2-mesh delivery forms + routing (needs nothing else).
2. Contract frames above (lane C review).
3. Host phone store, service.clients on every run, invite, pairing handler (needs R-A slice 9 on goat2).
4. Phone router + phone_may + remove_phone (lane E review).
5. R-E: Add phone QR, pending code dialog (ConfirmDialogHost), phone list with Remove.
An end-to-end run (M-A's pen/mobile client against a real host) is possible after 4.

## Open questions for the owner

1. phone_may default: the full UI minus identity/pairing controls (proposed), or a smaller first set (cards, threads,
   inbox answers)?
2. The pairing confirmation: code shown on the desktop and accepted there (proposed, as v1's 202 flow), or the code
   alone with no desktop accept?
3. More than 8 phones per machine is impossible (Pen cap). Enough?
## Revision 2 (2026-11-30): owner answers and review corrections

Owner (relayed by lane G): (a) a paired phone gets the full UI (threads, bots, inbox answers and approvals, settle and
snooze, send, stop, library, usage, PRs, per-person settings such as appearance and notifications) minus identity and
pairing controls (no adding or removing phones or machines, no mesh join or leave, no secrets or provider credentials,
no host shutdown); one phone_may check, deny by default for anything new. (b) The desktop accepts the code (Paper P1:
QR, the same code on both screens, desktop confirms). (c) 8 phones per machine is enough; the UI shows the cap.

Corrections taken in (they replace the matching text above):

- phone_may is an allow list keyed by ClientFrame kind (lane E 1): a frame kind not on it is refused (bad_frame,
  fixed text), so a frame added later reaches no phone until someone allows it. The first list follows owner (a); it is
  spelled out frame by frame in slice 4 for lane E's review, with terminal/TUI input, workspace file writes, provider
  sign-in, secrets, host settings that change Pen or the mesh, and every phone/machine/identity frame left off
  (lane E 2, M-A 2). A test sends an unknown kind and every left-off kind and expects the refusal.
- subscribe_cards from a phone: includeRemote is forced off, as on the peer router (lane E 3); a phone dials the
  machine it opens.
- Assets and uploads (lane E 4): the phone router also serves the asset GET and upload routes the UI uses on the TCP
  listener, behind phone_may, so images, html.render pages and attachments work on a phone.
- Remove phone fails toward revoking (lane E 5): memory drops the key, service.clients goes out and the phone's
  streams close even when phones.json cannot be written; the write failure is then reported. Adding a phone keeps the
  S16 rule (no add without a durable write).
- gen (lane E 6): kept in its own file next to phones.json and never below a time-derived floor, so a moved-aside
  phones.json never restarts it below what the node already saw.
- Attribution (lane E 7): a phone's commands act with the person's authority; the phone id is logged with each
  accepted command and the command dedupe is namespaced per client (local UI, each phone id).
- Pairing answers (lane E 8, R-E 4): answer_phone_pairing only on the local UI socket, only for a pending pairing of
  the current invite; a second answer is refused already_answered (fixed reason). phone_pairing_ended comes for every
  outcome, answered elsewhere included.
- Contract shape (R-E 1-6): the UI says "Pair a device" under "Devices that can connect"; one remove command takes a
  list (remove_phones {phoneIds}) for "Revoke all others"; the phone list is a subscribe_phones feed on the local UI
  socket only (id, name, platform, pairedAt, optional lastSeenAt and connected), not FleetSnapshot; create_phone_invite
  answers {inviteId, qr, expiresAt} and phone_pairing names its inviteId; the host announces a phones capability once
  slices 3 and 4 are on goat2, so R-E's controls stay Planned until then (PART1 Fast merge 6).
- Pairing answers stay byte-compatible with v1 PairResponse (pairingFlow.ts:63-73): 202, 204, 200 {deviceId,
  environmentId, label}, 409 {reason} (M-A 3).
- Relays in the QR (M-A 4): the host writes its Pen node's configured relays. The phone's decodePairQr accepts only
  relays compiled into its build, so both must come from one list per channel. pen/ has no such constant today; the
  proposal is one checked-in list per channel under pen/ (R-A's area), read by goat2-host when it builds the QR and by
  M-A's build. To settle with R-A before slice 3.
- pen/mobile additions for M-A (HandshakeHash, identity from the stored X25519 key) are forwarded to R-A.

## Open question for the owner: one pairing, many machines (M-A 1)

Part 9 says one QR pair shows the phone the paired machine and keeps the other machines visible when one is off. With
a per-host phones.json only the host that issued the invite lists the phone; every other node refuses its Dial.
v1's phone flow keeps one pairing record per server node id (pairingFlow.ts PairingRecord), so it already supports
one pairing per machine.

- Proposal, phase 1 (slices 3-4 as written): pair per machine. "Pair a device" on each desktop; the phone keeps one
  pairing per machine. Simple, no new replication, ships 12-01.
- Phase 2: one pairing for the whole mesh. The phone list becomes a replicated record (goat2-control, R-I, or a Pen
  mesh record, R-A), and every host sends service.clients from it; Remove revokes on every machine. Needs R-I or R-A.

Which one for 12-01, and who owns phase 2?
