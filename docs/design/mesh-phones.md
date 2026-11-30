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
