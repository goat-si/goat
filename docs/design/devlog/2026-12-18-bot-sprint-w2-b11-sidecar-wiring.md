# Bot sprint W2-B11: loopback sidecar slots wired into the unified bot channels manager (B-11)

## Goal

An owner can add a loopback HTTP+SSE sidecar slot in Settings > Channels, and the slot becomes a
two-way messenger channel. Inbound `message.inbound` events open bot turns as unlinked external
senders, under a fail-closed sender policy and on host-owned routing. Bot replies flow back to the
sidecar through a persist-before-send receipt ledger. Delivery confirmations upgrade receipts.
Other event types reach an injectable app event sink, which B-05 can wire from a higher layer.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `7bb52514635` (2026-12-18).
- Process: `$cxc-loop` is not installed on this Linux VM, so Plan, Audit, Build, Check and Done
  ran by hand and are recorded here. No kache on this VM (expected); `CARGO_INCREMENTAL=0` and
  the no-debug dev profile stayed untouched. Cargo installed the pinned toolchain from
  `rust-toolchain.toml` on first use; no `rustup` command was run by hand.
- Observed (read at baseline): `crates/goat2-host-channels/src/sidecar/` already held the
  loopback client, SSE decoder, slot supervisor and `SidecarRegistry` (max 32 slots) with tests,
  but nothing wired it to the unified manager, contracts, WS policy or UI.
- Observed: `ChannelPlatform` and `InputSource` are matched exhaustively across host-channels,
  host-core, host-ports and parity. `InputSource` decides personal capabilities
  (`crates/goat2-host-core/src/bot/capabilities.rs`). A sidecar input therefore needs its own
  variant: reusing `System` would skip the external-sender capability downgrade.
- Observed: every mobile import of channel types goes through `@goat2/client/bot-channels`
  (`packages/goat2-client/src/appState/botChannels.ts`). Mobile switches on `ChannelPlatform`
  without a default branch, so the generated union growing `"sidecar"` would break
  `@goat/mobile` typecheck unless the client narrows it.

## Decisions

- **Layering.** `goat2-host-channels` (layer 2) defines `SidecarAppEventSink` with a
  default no-op sink and `UnifiedBotChannelsManager::set_sidecar_app_event_sink`. It never
  depends on the scheduler (layer 6). `python3 scripts/check-layers.py --manifests` is green.
- **Contracts (L0).** Added `ChannelPlatform::Sidecar`, the ops `ListSidecarSlots`,
  `UpsertSidecarSlot{slot}`, `ReconnectSidecarSlot`, `StopAndRestartSidecarSlot` and
  `RemoveSidecarSlot`, the results `SidecarSlots` and `SidecarSlot`, and the types
  `SidecarDeliveryReceiptState {PendingSend, SidecarAccepted, UpstreamConfirmed, Failed}`,
  `SidecarDeliveryFailureReason`, `SidecarSlotSettings`, `SidecarSlotView` and
  `SidecarSlotInput` (write-only `bearerToken`). Also `host_status.sidecars`,
  `InputSource::Sidecar`, and the `thr_sidecar_` prefix, which the untrusted and external
  thread predicates both count. Removal reuses `BotChannelResult::Removed`. Connection ops that
  name `platform: sidecar` fail as an invalid request, and `list_connections` with
  `sidecar` lists none.
- **`InputSource::Sidecar` is an external human sender**, handled like Telegram: human
  priority, `NO_PERSONAL_CAPABILITIES`, Slack origin denied, an external channel source, and a
  sender note in the engine text.
- **Storage.** Manifests live at `<dataDir>/sidecars/<slot_id>.json` (written `0600` with an
  atomic rename, `deny_unknown_fields`, never holding the token). Each manifest's
  `secretRef` is `sidecar:<slot_id>:bearer`. The token sits in a `FileSecretStore` at
  `<dataDir>/channels/sidecars/secrets`, under a SHA-256-derived file name so the name is
  portable (no `:` on Windows). State lives in
  `<dataDir>/channels/sidecars/sidecar_state.sqlite`. Slot ids follow
  `^[a-z0-9][a-z0-9_-]{0,63}$`.
- **Inbound gate**, the same for message and non-message events:
  (1) the slot manifest exists and is enabled;
  (2) fail-closed sender policy, where an empty `allowedSenderIds` rejects everyone unless
  `openDm` (default off). A `delivery.confirmed` that names no sender is attributed to the
  recipient of the reply it confirms;
  (3) host-owned bot, runtime mode (default `approval-required`) and attachment policy, with
  `linked = false`. Attachments are never fetched. They are listed as a text notice when
  allowed and reported as dropped otherwise;
  (4) dedup key = `evt:<event id>`, or `sha256:` over slot, type and canonical JSON. The key
  never uses `received_at_ms`. `INSERT OR IGNORE ... 'Pending'` runs before dispatch, and
  only after downstream admission does the row move to `Delivered` and the cursor commit in the
  same transaction. Bot turns bind `client_request_id = sidecar:<slot>:<key>`;
  (5) dispatch.
- **Committed cursor.** `SidecarSlot` takes an optional `SidecarCursorProvider` and reads it
  on every connect and reconnect, at boot and mid-run. `Pending` rows replay before the slot's
  stream opens. Admission gives up after 8 counted failed attempts (`Failed`). Drops and
  ordering are covered under "C-gate review log" below.
- **Outbound.** `request_id = sha256(thread_id \0 run_id \0 reply_seq)`. Run ids come from a
  new `read_thread_reply_items` sink method; the default implementation reports none. Rows are
  persisted as `PendingSend` in the same transaction that advances the reply cursor, before any
  HTTP send. HTTP 2xx means `SidecarAccepted` and stores only `status`,
  `externalMessageId` (at most 128 ASCII characters) and `accepted`. `accepted: false`
  and non-retryable 4xx statuses fail the row as `Rejected`. A 401/403 fails it as
  `Unauthorized`, alerts the owner through the app sink, and stops the flush; there is no retry
  loop. Transport errors keep `PendingSend` and retry on a per-row backoff with the same id.
- **Deviation from the spec: slot state after a 401/403.** The existing `SidecarSlot` already
  moves to `Failed` and halts its stream on a 401/403, which is stricter than `Degraded`. It
  was kept, so no credential retries happen until the owner reconnects or updates the token.
- **`POST /shutdown`** is sent only by `StopAndRestartSidecarSlot` and `RemoveSidecarSlot`.
  Host shutdown, settings saves and `ReconnectSidecarSlot` halt without it, because the sidecar
  process belongs to the owner.
- **Replaced manager.** A bridge started on a data dir that already has a live bridge shuts the
  earlier one down first, so the same slots never stream twice.
- **Phone policy** (`crates/goat2-host-ws/src/ws/phone_policy.rs`): `ListSidecarSlots` needs
  `orchestration:read`, `ReconnectSidecarSlot` needs `settings:write`, and upsert (it
  carries the token), stop-and-restart (it sends `POST /shutdown`) and remove are
  `LocalUiOnly`. `BOT_CHANNEL_PHONE_POLICY` in `botChannels.ts` mirrors this exhaustively.
- **Client narrowing.** `@goat2/client/bot-channels` exports messenger-only
  `ChannelPlatform`, `ChannelConnectionConfig` and `BotChannelResult`, keeps the full union
  as `BotChannelPlatform`, and narrows at runtime with `toMessengerBotChannelResult`
  (client-runtime applies it). `apps/mobile` is untouched and its typecheck stays green.
- **Runtime gate.** Like Discord and Telegram connections, enabled slots start whenever the
  host opens the unified channels manager. `host_status.sidecars` (management from Settings) is
  on only while `bot_channels_enabled` is on.

## C-gate review log (Astra 6.3, high / default)

| Round | Head | Verdict | Fixed in |
|---|---|---|---|
| 1 | `8a76809240` | FAIL (6 P0, 8 P1) | `019e456e0d` |
| 2 | `019e456e0d` | FAIL (5 P0, 7 P1) | `3cb5ec494b` |
| 3 | `3cb5ec494b` | FAIL (3 P0, 6 P1) | `1d4cfa7d1b` |
| 4 | `1d4cfa7d1b` | FAIL (2 P0, 2 P1) | `7919de0271` |
| 5 | `7919de0271` | FAIL (0 P0, 1 P1) | `5d956b8092` |
| 6 | `5d956b8092` | FAIL (0 P0, 1 P1, 3 P2) | `2038b296e5` |
| 7 | `93e683094c` | PASS (0 P0, 0 P1, 0 P2) | |
| 8 | `fe13885bbd` (v2 follow-up) | PASS (0 P0, 0 P1, 3 P2) | first P2 fixed in the v2 commit |

Decisions taken in response (each has a regression test in
`crates/goat2-host-channels/src/sidecar_bridge/tests.rs`):

- **Strict in-order admission.** An event that cannot be recorded, decided or admitted ends
  the slot generation. After a backoff (500 ms × 2^attempts, at most 30 s), the next generation
  replays the `Pending` rows first and stops at the first one that still fails. Only then does
  it resume the stream from the committed cursor. The cursor therefore only moves over a
  contiguous prefix of final events. This replaces the round-1 position that the ledger alone
  made a skipped cursor safe.
- **Drops.** Bridge slots end their SSE task at the first queue drop
  (`SidecarSlotConfig::stop_stream_on_drop`). Every queued event precedes the gap and is
  processed, then a fresh generation resumes. Each generation makes progress, so there is no
  overflow livelock.
- **Generations.** Every start and stop of a slot takes a new generation number. Launches,
  pumps and postponed restarts act only for the current one, and a slot that stopped on rejected
  credentials is never restarted automatically. Replays run outside the data-dir lock under a
  per-slot replay mutex, and registration happens under the lock. A per-data-dir lock, a
  `ready` handover barrier and a predecessor chain make a manager replacement complete before
  any settings op runs.
- **Credentials.** The bearer token is stored as `{baseUrl, token}` and used only with that
  endpoint. Any partial write, crash between writes, rollback or hand-edited manifest fails
  closed. A token must be entered again for a new slot, a replaced unreadable manifest or a new
  base URL. The token is redacted from inbound data (raw and after JSON decoding), SSE ids, event
  types and ack bodies at the transport boundary. A token-bearing upsert is refused before a
  Pen 2 relay and again at peer admission.
- **Credential rollback (rounds 4 and 5).** The bound token is checked before any endpoint
  state is retired. A save that rotates the token first reads the stored token, and a read
  failure fails the save before the slot is stopped. A failed token write is reported and
  leaves the previous token in place without a restoring write (the secret store keeps the old
  value on a failed write). If the manifest cannot be saved after a successful token write, the
  previous token is put back, and the previous generation restarts only when that succeeded.
  Otherwise the slot stays stopped and the error says why. Tests use an injectable secret
  store that fails on demand.
- **Credential revision (round 6).** The stored token and the manifest carry the same
  non-secret `credentialRevision` (32 hex characters, new on every token change). A token is
  used only with a manifest naming its revision. A failed rollback therefore stays stopped
  through a manual reconnect and a host restart, until the owner saves the slot again with a
  token.
- **Fix-forward (round 6 P2s).** The Connectors Hub shows sidecar status only on this host's
  cards (a remote machine's card has no local slot to read). The Open DM warning and the
  summary badge appear only while no sender is listed, since a listed sender set still
  restricts senders. The blocked-replay regression waits on admission and registration
  signals instead of fixed sleeps.
- **Launch status.** A slot whose stream is being launched shows as starting, and a launch
  failure shows as failed with its error. Settings reloads after a save and while a slot
  settles.
- **Endpoint epochs.** The first start records the slot's endpoint. A start on another endpoint
  drops the old inbound ledger, cursor and conversation routes and fails held replies, in one
  transaction; a failure keeps the slot stopped. Thread ids hash slot, endpoint, bot and
  conversation, and replies read across an endpoint change queue nothing. An event is decided
  only by the settings of the endpoint generation that read it.
- **Identity and routing.** An event's SSE identity is its own frame's id; long or non-ASCII ids
  are keyed by their hash. Only an id the client can send back as `Last-Event-ID` becomes the
  cursor. The inbound row pins its route (thread and bot) before the first dispatch. Direct
  conversations reply to their sender; group conversations reply to the conversation, and their
  confirmations must name an allowed sender.
- **Sends.** A non-JSON or oversized 2xx counts as accepted with no metadata. An oversized
  request is permanent (`Rejected`). Transient failures back off per row (1 s × 2^attempts,
  at most 60 s) and give up after 20 attempts.
- **Read classification.** `list_sidecar_slots` is a read for bot-write fencing and for remote
  reads.
- **Outside this slice.** On `origin/goat2`, `ConfigureByob` messenger credentials take the same
  Pen 2 relay path. Reported to the hub; not changed here.

## Pre-verification follow-up (PR #6433, v2)

The hub's verifier ran `32850d2bc4` against the newer `origin/goat2` checks and raised three
items, fixed in one fast-forward commit.

- **SQLite WAL pragmas.** The upstream `sqlite-wal-missing-pragmas` guard requires both
  pragmas wherever WAL is enabled. `sidecar_state.sqlite` now sets `auto_vacuum = INCREMENTAL`
  before any table exists. A file created without it is rebuilt once with `VACUUM`, which works
  in WAL mode and keeps the data. The store also sets `journal_size_limit` to 4 MiB, as the
  client cache does, and runs `PRAGMA incremental_vacuum` to the end after the retention prune.
  Each step frees one page, so a single `execute_batch` call freed only one (round 8, P2). The
  upstream analyzer reports 2 findings on the old file and 0 on the new one. Tests read the
  pragma values back from the store's connection and check that no free pages remain after a
  prune.
- **Owner alerts in production.** The default sink only logged alerts, and the proactive
  channels (attention feed, push) are owned by host-core. The bridge now keeps each slot's
  latest alert until the slot starts again. It returns it as `ownerAlert` on the slot view, an
  optional, additive contract field. Settings and the Connectors Hub show it under the summary
  line. The app event sink still receives it, so B-05 can add a proactive notification. No
  host-core production lines changed.
- **File size.** `sidecar/slot.rs` had grown to 1018 lines. The health watchdog loop moved
  into a child module, `sidecar/slot/watchdog.rs`, so `slot.rs` is now 877 lines.


Round 8 left two P2s for follow-up. First, a reply POST that was already in flight when its slot
restarted can record its alert on the new generation. Second, a slot view already open in
Settings shows a later alert only after its next refresh.


## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-sprint-w2-b11-sidecar-wiring` | W2-B11 | contracts, host-channels, host-ports/core/ws, client, web | see PR description head (2026-12-18) |

## Verification Proofs

All runs are fresh at `93e683094c` (the round-7 reviewed head; later commits touch this devlog
only), sequential on a 4-core, 15 GB VM with `CARGO_INCREMENTAL=0`.

| Check | Result |
|---|---|
| `cargo test -p goat2-host-channels` | 372 passed, 0 failed (sidecar filter 61/61; 9 repeated runs green) |
| `cargo test -p goat2-contracts` | 914 passed, 0 failed |
| `cargo test -p goat2-host-ws` | 540 passed, 0 failed, 1 ignored |
| `cargo test -p goat2-host-ports` | 396 passed, 0 failed |
| `cargo test -p goat2-host-peer --lib remote_settings` | 15 passed |
| `cargo test -p goat2-host-core --lib` (sidecar, sender note, Telegram, bot channel sink, human priority, bot write filters) | 29 passed |
| `cargo check --workspace --all-targets` | ok |
| `cargo clippy` on the five changed crates, `--all-targets -D warnings` | ok (`-j 1`; a `-j 3` run was killed by the memory cgroup) |
| `python3 scripts/check-layers.py --manifests` | ok, 74 crates, 0 violations |
| `@goat2/client` typecheck + tests | 2605 passed |
| `client-runtime` typecheck + `unifiedBotChannelMethods.test.ts` | 6 passed (vitest under the pinned Node 26.12.1; the VM's default Node 22 is refused by the runtime guard) |
| `@goat/mobile` typecheck | ok, no `apps/mobile` edits |
| `apps/web` typecheck | ok |
| `apps/web` unit tests, `src/settings` + `src/host/fake-host` | 838 passed |
| `apps/web` full unit suite (`--maxWorkers=2`) | 8825 passed, 7 failed in 4 files (see below) |
| `node scripts/check-web-i18n.ts` | 9 languages, 0 missing keys, 0 problems |
| `node scripts/check-ratchets.ts` | ok; no ceiling raised (6 ratchets lowerable, not lowered here) |

Full web suite failures, none in files this branch touches. `developerSettings.test.tsx` (4),
`ProofTimelineCard.test.tsx` (1) and `liveVoiceV2.test.ts` (1) fail the same way on the exact
base `7bb5251463`. `recessedPrecisionGate.test.ts` (1) hits its 5 s timeout while scanning every
web file on this VM; with `--testTimeout=120000` it passes 5/5, and the matching ratchet
`recessed-precision-web-invariants` is 0/0.

Red to green: each C-gate fix has a regression test that fails with the fix removed. Round 5:
the unreadable-store and failed-restore tests fail under the old rollback. Round 6: both
credential-revision tests fail without the revision comparison, and the three new web tests
fail without the UI changes.

Screenshots (Playwright, fake host `?fake=settings-channels`): Settings › Channels in light and
dark, the sidecar section in light and dark, and the add form.

## Open Gaps

- B-05 wires a real `SidecarAppEventSink` from the scheduler layer. Until then, app events are
  admitted and dropped by the no-op sink.
- Mobile Settings surface for sidecar slots: lane W2-B09.
