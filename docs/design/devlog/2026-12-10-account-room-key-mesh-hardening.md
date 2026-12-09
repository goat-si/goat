# Account Auto-Pen Slice 2b hardening: mesh-wide room key and durable phone revocation

## Scope

- **Work class**: C4 (E2EE key material, revocation, cross-machine replication). Pen daemon (Go) and Rust host only; no
  `apps/mobile` or `apps/web` change, no listener or endpoint-advertisement change, `crates/goat2-host-core/src` untouched.
- **Base**: `origin/goat2` `d19a1a5500` (after #4929 `bd821c24626`).
- **Source of the deltas**: parallel PR #4948 (`goat/036a1fb5` @ `f7d4c9adf2b`), adapted.
- **Gap closed**: #4929's devlog follow-up 2. Each desktop minted its own room key, never rotated it and kept no
  revocation record, so a removed phone kept the key and a second machine kept serving it.

## What landed

- `pen/internal/daemon/account_room_key.go`: one replicated state per (account, mesh): epoch, key, revoked phones
  (Noise key -> latest revocation time) and revoked members, stored as a single atomic 0600 `account-room-state.json`.
  A #4929 `account-room-key.json` key migrates as epoch 1, and an unreadable state file is moved aside so the daemon
  still starts. Members exchange state over a member-only Noise_IK stream (`account-room-key`, KindSession). The
  merge unions revocations and never keeps a key that predates one: if neither side covers the union, or the covering
  side has the lower epoch, it mints a fresh key at max(epoch)+1. Otherwise the higher epoch wins, then the lower
  CreatedBy, then the lower key bytes.
  `account.room.key` takes the caller's Noise key and pairing time. It refuses a phone revoked mesh-wide at or after its
  pairing time (`phone_revoked`). On a multi-member mesh it also refuses until this node has exchanged state with every
  other member within 2 minutes (`revocation_sync_required`). `account.room.rotate` records revoked phones, mints the
  next epoch and pushes it. A member revocation in the mesh view also mints a new key.
- Every key commit runs under `acctSave` and checks `acctGen`, sign-in and the binding, so a sync or rotation that
  finishes after sign-out, deletion or `replaceMesh` cannot bring a key back. Logout, deletion and `replaceMesh` zero and
  delete the state. The old `LocalAccountState.RoomKey` field is removed.
- `crates/goat2-host-mesh/src/phones_room_revocations.rs`: `Phones::remove` writes the removed Noise keys to
  `mesh/phones.room-revocations.json` before it changes memory, the node or `phones.json`. A background task replays
  the journal to Pen `account.room.rotate` on every Pen registration (1 s doubling to 60 s) and drops each chunk only after
  Pen confirms it. If the journal cannot be written, the removal still happens and the rotation is tried once directly.
- `crates/goat2-host-ws`: `require_owner_phone_account_access` attaches the verified phone (Noise key and `paired_at`),
  and `GET /api/account/room-key` forwards both to Pen. It maps 403 `phone_revoked` and 503
  `revocation_sync_required`, adds `epoch` to the response, and refuses a key that comes without an epoch.

## Decisions (what was not lifted from #4948, and why)

- **Three regressions fixed while porting**: (1) #4948's revoked set only grew, so a phone removed and later paired
  again could never fetch the key again. The check here compares the revocation time with the pairing time.
  (2) Rotating on a signed-out or unbound node returned an error, which would have blocked phone removal on QR-only
  hosts; here it answers `rotated: false`. (3) Rotation and merge ran outside `acctSave`; here they are fenced.
- **Not lifted**: the three-step staged phone commit (`phones.staged.json` / `phone_staged_block.json`). #4929's
  `acctGen` fence with checked rollback already covers the logout race, and porting it would duplicate that path.
  Also not lifted: the desktop presence publisher and epoch-bound room tags (`pen/internal/accountroom`), which change the
  wire format mobile reads and need a mobile change; and the mobile sign-out invalidation store, which lives in
  `apps/mobile`.
- **Availability tradeoff (kept from #4948)**: on a multi-member mesh, one member that has been unreachable for over
  2 minutes makes every member refuse the room key (503) until it is reachable. A member that answers with no account
  room (signed out) counts as synced.
- **Known limits**: revocation times from different machines are compared across their clocks; revoked sets keep the
  newest 512 phones and 512 members; removing a phone on one machine does not remove it from another machine's
  `phones.json`, which only loses access to the room key.

## Verification

Recorded in the report for the pushed head (fresh runs).

