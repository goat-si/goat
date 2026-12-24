# Sealed secret answers and the Vault fence (SV-2)

## Goal

A person answers an agent's request for a secret on a phone, and a machine in between cannot read the value. This part
is the host side. It also brings the Vault fence as a library with its launcher. No agent runs behind the fence yet.

## What is in this change

- **Sealed format** (`goat2-pen-proto/src/secret_seal.rs`): X25519, HKDF-SHA256, ChaCha20-Poly1305 and Ed25519. The host
  makes a new key for each request and signs the request with its Pen identity. The phone checks both, pads the value to
  a fixed size, seals it and signs it. A second implementation in Python reproduces the fixed test vector.
- **One-time intake** (`goat2-host-mesh/src/secret_intake`): a request is recorded as used, on disk, before anything is
  decrypted. A failure after that closes the request, and the agent has to ask again.
- **Through a hub**: the hub passes the envelope on once and cannot open it.
- **Revoke gate**: values from a phone or machine that was removed are refused at every use, also after a restart. After
  a start they wait until the phone list and a fresh Pen snapshot were compared. A ledger that was lost, replaced,
  damaged or is an older copy blocks secrets until 25 hours after the last sealed answer, the longest life of a stored
  value. New answers, also ordinary ones, are refused in that time. A machine that never got a sealed answer is not
  blocked, and a copied or moved data folder goes on as before.
- **Route report**: `open_secret_intake` tells every device how its answer would travel. Only a phone with a registered key
  gets an offer to seal.
- **Caller check**: an agent run can use no command about secrets. The handlers take a proof value, so a new way in cannot
  leave the check out.
- **Wire**: compressed client frames with a secret are refused. Webhook and share answers are `no-store`. A test reads all
  write routes and fails for a new one that is neither `no-store` nor listed with a reason.
- **Ordinary sandbox**: `secret-files` is hidden next to `secrets` in the three default data folders. A custom data folder is
  not hidden: the host does not pass its path to the sandbox. That was so before this change.
- **Fence and launcher** (`goat2-sandbox`): policy, plan, Linux and macOS enforcement, and `goat2-sandbox-exec` in the Linux
  and macOS packages. See [the follow-up](2026-12-23-vault-fence-follow-up.md) for what is missing before it can be used.

## Decisions

- No app sends sealed answers yet, and the host does not announce the feature (`host_status.secretIntake` stays absent).
  The phone apps get it in a later change. Until then a hub can read what a phone sends through it. The web card
  says so and stays locked until the person trusts the hub. Changed on 2026-12-24: the apps seal for checked machines and
  the host announces it, see [the mobile sealing entry](2026-12-24-secret-vault-mobile-sealing.md).
- A phone may take the target's id only from its own pairing with that machine or from a person who compares it. An id
  that a hub reports is never trusted.
- A route to another machine is reported as `pen_relay_sealed` even when the link that is up now is direct, because the
  answer opens its own stream, which may take a relay.
- Every session counts as unfenced for now, so GOAT must not use a saved secret on its own. `secret.fetch` uses one only
  after a person approves that request.

## Known limits

- Sealing protects against a hub that records or changes traffic. A hub with full rights on the target has other ways,
  such as opening a terminal there.
- The host cannot tell a tunnel without proxy headers from the window of its own computer, and reports `local`.
- Revoked values are blocked, and removed from disk only once `SecretRequests::discard_answer` from the Vault storage change
  is connected (`SecretIntake::set_remove_answer`). Until then they expire after 24 hours. Connected on 2026-12-24.
- A value the agent already read cannot be taken back.
- A ledger file from before a crash that is put back next to its newer `-wal` file is not noticed, and neither is a deleted
  marker together with a ledger that does not open.
- An older copy of the whole data folder looks like the current one. Sealed answers from after the copy are then missing
  in the ledger and in the stored secrets alike.

## Reviews

Independent reviews of each part. Findings and fixes are in the commits.

- Intake and hub route: passed in the second round.
- Revoke gate, route report and caller checks: failed at `55e680687c` with 3 High findings, all reproduced by the reviewer.
  Passed at `6947ee7881` in the second round, with 3 Medium findings in rare cases.
- Whole branch before the PR: failed at `6947ee7881` with 1 High finding. A copied data folder blocked new secret answers for
  25 hours, also on a machine that never got a sealed one. Fixed since, together with the Medium findings about the ledger. Passed at `59cc7f791c` in the second round. Its two
  new Medium findings about the length of a block are fixed too, without another review.
- Vault fence: failed twice. The second round has 3 High findings open. They are in the follow-up, and nothing uses the
  fence.
