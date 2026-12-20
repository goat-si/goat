# Bot sprint W2-B02: public webhook ingress, Stage 1

## Goal

Backlog `B-02`, Stage 1: webhooks from the public internet reach a GOAT Hub through an isolated edge with honest
answers. A sender gets `200` only once the Hub has durably committed the delivery to `gateway.sqlite` (never after
bot work), `409` for a replay (including the 72h signature-only window), `503` + `Retry-After: 5` when the Hub is
offline, pinned and offline, moving between Hubs or its outbox is full, and `504 hub_store_timeout` (retryable) when
the Hub's uplink is live but the commit does not arrive within the store deadline. Custom domains are per tenant.
Webhook tasks stay machine-local by default; an owner can opt in to portable webhooks that follow an Auto-Hub
failover through a quarantined, journaled transfer that cannot double-deliver or lose an accepted delivery.

Stage 2 (after GOAT2GOAT lane P3-D): the relay core serves `webhook_ingress` on its listener and attaches the Pen
uplink to the Hub, and the production relay adapter of the Auto-Hub transfer becomes live.

Process: `$cxc-loop` is not installed on the lane VM, so the lane ran Plan, Audit, Build, Check, Done by hand.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `7bb5251463` (includes P3-0 #6333, `crates/goat2-pen-relay` scaffold), 2026-12-18.

- Observed (read): the host's public ingress is `POST /v1/hooks/{webhook_id}` on the main router in
  `crates/goat2-host-core/src/gateway/mod.rs` (with `/api/gateway/*` and `/s/{token}` beside it). Header hygiene
  at `gateway/mod.rs:118-135` refuses `x-goat-internal-*`, non-ASCII values and repeated names with `400`. Any
  verify error other than an unknown endpoint became a bare `503`.
- Observed (read): a full webhook outbox surfaced as `GatewayStoreError::CorruptData("webhook outbox capacity
  reached")` (`crates/goat2-host-gateway/src/gateway/outbox.rs` at `7bb5251463`), the same kind as real
  corruption.
- Observed (read): `WebhookIngressGateway` loads endpoints only when it is constructed, so a second gateway over
  the same `gateway.sqlite` never saw a later registration.
- Observed (read): `crates/goat2-host-bot/src/bot/auto_hub/archive/routines.rs` already keeps webhook and
  gate-script routines machine-local (#6215), i.e. `portable_webhooks = false` is today's behaviour.
- Observed (read): `webhook_admissions` / `webhook_deliveries` live in `scheduled-tasks.sqlite`
  (`crates/goat2-host-ports/src/scheduled_tasks/store.rs:1100-1200`), the outbox and replay nonces in
  `gateway.sqlite`: a webhook's state spans two WAL databases.
- Observed (read): the client fallback path in `packages/client-runtime/src/goat2/scheduledTasksMethods.ts` was
  `/webhooks/{id}`, a route the host does not serve.

## Decisions

- Contracts are peer wire only (`crates/goat2-contracts/src/public_webhook.rs`, no TypeScript binding, like
  `pool_replica`). `goat2-pen-relay` (layer 3) takes no new dependency: it keeps serde mirrors in
  `webhook_ingress/wire.rs`, and both crates parse the one fixture `crates/goat2-contracts/src/public_webhook_v1.json`
  so the shapes cannot drift. The fixture sits beside the source because `tests/fixtures/` feeds the TypeScript
  fixture generator.
- `WebhookEdgeAck` = `Stored | Duplicate | Rejected(u16) | HubOffline | HubStoreTimeout`. `Duplicate` answers
  `409`, matching the gateway's existing replay status. The bodies and `Retry-After` are the same on the Hub
  (`gateway::edge::edge_response`) and at the relay edge (`webhook_ingress::ack_response`).
- The relay forwards the delivery path as `/v1/hooks/{webhook_id}`: neither the opaque token nor a URL secret is
  persisted in the Hub's outbox. Caller `X-Forwarded-For`/`Forwarded`/`X-Real-IP` and hop-by-hop headers are
  dropped and the verified TCP peer is sent instead. `Authorization` is dropped unless the registration sets
  `hosted_relay_bearer_opt_in`.
- URL secret segment: the edge routes and validates `/v1/hooks/{token}/{url_secret}` and forwards the secret in
  its own field, but no gateway endpoint declares a URL secret yet, so the Hub refuses such a delivery with `404`
  instead of accepting it without the check (`gateway::edge::handle_edge_delivery`).
- Registrations are keyed by token, one token per webhook; a token rotation is a new registration at a higher
  epoch and the old token stops resolving. An Auto-Hub move is `Active -> Migrating -> Active(epoch + 1)`; the hold
  needs the old Hub's signed lease-revoked proof or the relay's expired-epoch fence; the bind update is signed by
  the new node, must be exactly `held + 1`, and a pinned (non-portable) webhook never moves to another node.
- Quarantine is three staging tables in `gateway.sqlite` (`webhook_transfer_staging` with the secret still sealed,
  `webhook_replay_nonces_staging`, `webhook_outbox_staging`). Activation writes the endpoint and its nonces in one
  transaction (an endpoint is never live without its replay history); promotion moves the outbox and clears
  quarantine in one transaction and is not refused by the outbox caps (those deliveries were already answered
  `200` on the old Hub).
- `verify_delivery` loads an endpoint it does not know from the shared store before answering `404`, and
  `sync_endpoint_from_store` re-reads one endpoint. That lets the isolated listener and a transfer activation be
  served without a restart and without changing `gateway/mod.rs` beyond the one module line.
- The isolated local listener lives in `crates/goat2-host-gateway/src/gateway/isolated_webhook_listener.rs`, not in
  `goat2-host-core/src/gateway/` as the lane brief named it: the first version there put
  `host-core-src-lines` at 91810 / 91495 (+315) and that ratchet only shrinks (PART_HOT W4). The brief also requires
  zero weakened ratchets, so the code moved down a layer; it needs no `Host` (the caller passes the store and the
  approval values and tracks the task), and host-core's `pub use goat2_host_gateway::gateway::*` still exposes it as
  `goat2_host_core::gateway::isolated_webhook_listener`. `gateway/mod.rs` ends with no change at all.
- One boot entry, `goat2_host_bot::bot::auto_hub::webhook_transfer::start_webhook_ingress`, runs after host
  recovery: transfer journal recovery, then the isolated listener, then `start_scheduler_webhook_consumer`. That keeps
  the "journals before the consumer" order in one place and `goat2-host-src-lines` at 14337 / 14339.
- The listener serves `POST /v1/hooks/{webhook_id}` and `GET /healthz` only; `/v1/bots/{id}/messages` (B-08) is not
  routed until B-08 lands. `GOAT2_WEBHOOK_LISTEN_ADDR` (an IP literal `ip:port` or `unix:/abs/path`) joined
  `HOST_RUNTIME_ENV_KEYS` so child agents and test hosts never inherit it.
- Portable transfer (Kimi 3.1 slice): the imported task stays inert (`enabled = false`, `next_run_at_ms = NULL`)
  until activation; the secret is sealed with an ephemeral X25519 key, HKDF-SHA256 and ChaCha20-Poly1305 with the
  recipient node id and transfer id as associated data (never a room key). The Stage 1 production relay adapter
  answers `relay_unavailable`, so a portable transfer cannot start and boot recovery keeps any quarantine.
- The display-only `publicWebhookBaseUrl` is an optional fourth argument of `webhookAddress` with the validator
  `parsePublicWebhookBaseUrl` (precedence `endpoint.url` -> valid base + `/v1/hooks/{id}` -> local `httpBaseUrl` ->
  bare path). Persisting it as a `person_only` owner setting was not done: `PERSON_ONLY_KEYS`, `ALL_KNOWN_KEYS` and
  `ALL_SETTING_DESCRIPTORS` are tied to `HostSettings` fields, so it needs contracts, validation and Settings UI
  changes (Stage 2).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-sprint-w2-b02-public-webhook-ingress` | W2-B02 | B-02 Stage 1 | base `7bb5251463`; code tip `c69679b65b` (2026-12-18) |

Commits: `d9f1a73776` contracts + gateway edge/transfer; `da2bc19977` pen-relay `webhook_ingress`; `3960ed856b` Auto-Hub
portable transfer; `aa35f16998` listener, boot hook, client paths; a clippy-reason and fmt follow-up; `cbb766f580`
listener moved to `goat2-host-gateway` with the single boot entry; `0cc81b2d7c` review round-1 fixes; `c69679b65b`
review round-2 fixes; devlog commits on top.

## Verification Proofs

Observed on the lane VM (Linux, 4 cores, `CARGO_INCREMENTAL=0`, no kache) on `cbb766f580` unless noted.

| Command | Result |
|---|---|
| `cargo test --locked -p goat2-contracts --lib public_webhook` | 8 passed |
| `cargo test --locked -p goat2-host-gateway` | 82 passed (incl. 9 transfer/edge, 8 listener) |
| `cargo test --locked -p goat2-pen-relay` | 31 passed (14 `webhook_ingress`) |
| `cargo test --locked -p goat2-host-ports --lib scheduled_tasks::webhook_transfer` | 3 passed |
| `cargo test --locked -p goat2-host-bot --lib auto_hub::webhook_transfer` | 10 passed |
| `cargo test --locked -p goat2-host-bot --lib auto_hub::archive` | 27 passed (reported by the Kimi slice, `3960ed856b` tree) |
| `cargo test --locked -p goat2-engine-api --lib host_runtime_env_keys` | 1 passed (`aa35f16998`) |
| `cargo clippy --locked` on contracts, host-gateway, pen-relay, engine-api, host-core, host-ports, host-bot `--all-targets` | no warnings |
| `cargo check --locked -p goat2-host --all-targets` | ok |
| `cargo fmt --all -- --check` | clean |
| vitest `runtime/webhookAddress.test.ts` (@goat2/client) | 8 passed |
| `vp test run src/goat2/scheduledTasksMethods.test.ts` (client-runtime, Node 26.12.1) | 7 passed |
| `pnpm --filter @goat2/client typecheck`, `pnpm --filter @goat2/client-runtime typecheck` | ok |
| oxlint on the four changed TS files | exit 0 |
| `pnpm check:ratchets` | exit 0 (`goat2-host-src-lines` 14337 / 14339, `host-core-src-lines` 91486 / 91495) |
| `python3 scripts/check-layers.py --manifests` | ok, 74 crates, 0 violations |
| `node scripts/check-discipline.ts origin/goat2` | 0 findings |

Red -> green (the fix removed on purpose, the test run, the fix restored and the test re-run):

- Full outbox mapped back to `CorruptData`: `gateway::transfer::tests::full_outbox_is_its_own_retryable_error` FAILED; green after restore.
- Lazy endpoint load disabled in `verify.rs`: `second_gateway_follows_the_shared_store` and
  `staged_transfer_is_quarantined_until_activation_and_keeps_72h_replay` FAILED; gateway 74/74 after restore.
- Bearer drop disabled in the relay edge: `stored_forwards_verified_peer_and_never_the_token` FAILED; green after restore.
- Client fallback back to `/webhooks/`: `uses the host ingress path when a webhook routine has no public URL` FAILED
  (`expected '/webhooks/task-hook' to be '/v1/hooks/task-hook'`); green after restore.
- Reported by the Grok slice: the listener tests first failed 7/8 (a blocking client stalled the runtime; the Unix
  socket mode was 0755) and the validator accepted `https:///missing-host`; both fixed before commit.

NOT RUN: `cargo test --workspace`, `cargo test -p goat2-host` integration tests, macOS and Windows runs, the
Playwright/e2e suites, a live relay or Pen uplink (Stage 2), `scripts/disk-preflight.sh` (exits 1 on this VM: kache
and the OpenSSL development package are missing; 237 GB free), CI on a pushed branch (lane hands over a bundle).

## C-Gate review (Astra 6.3, high, default tier)

Round 1 on `cbb766f580`: CHANGES_REQUIRED, six P1 and three P2 (the reviewer reproduced the first P1 with the
pinned SQL). Fixed in the round-1 fix commit:

| Finding | Fix |
|---|---|
| P1 promotion exposed staged rows while the imported task was still disabled (the consumer finishes those as failed) | target order is now: endpoint activated under a target fence -> bind update -> task enabled -> one gateway transaction promotes the rows and drops the fence; the race test asserts a visible row always has an enabled task |
| P1 the source consumer could still dispatch exported rows | new `webhook_transfer_fences` table: `fence_webhook_for_export` before the hold; while fenced, `enqueue_webhook` refuses (`webhook_migrating`, a retryable 503) and `pending_webhooks` skips the webhook; the export returns `Draining` while a source admission is still `pending` |
| P1 the relay edge captured the registration before reading the body | the edge re-reads the registration after the body and answers 503 `migrating` when the epoch, node or hold changed; the Hub-side fence refuses a late store anyway |
| P1 recovery rolled back on any other node or newer epoch and deleted live state by webhook id | rollback only on exactly the old epoch; anything else is deferred; rollback goes through `discard_activated_webhook_import` (only under its own target fence) and retirement through `retire_exported_webhook` (only under its own source fence) |
| P1 a higher-epoch re-registration replaced the account and node and lifted a hold | it must keep the account and the node and is refused while the binding is `Migrating` |
| P1 derived `Debug` printed the token, URL secret, header values, query and body | hand-written redacted `Debug` on `PublicWebhookRegistration`, `PublicWebhookDelivery` and the relay mirror, with sentinel tests |
| P2 activation enabled a task disabled on the source | disabled tasks are not exported (`TaskDisabled`) |
| P2 bundle validation differed from the gateway's | `stage_webhook_transfer` runs the gateway's own endpoint validator |
| P2 the Unix listener removed a live socket | an existing socket is removed only when nothing answers on it (`AddrInUse` otherwise) |

Round 2 on `0cc81b2d7c` (continued review): the round-1 fixes held (target order, ambiguous-epoch deferral, relay
re-check, registration guards, redaction, canonical validation); four new P1 and two P2 on the source side:

| Finding | Fix |
|---|---|
| P1 a row the consumer read in its batch before the fence could still be admitted after it, so both Hubs dispatch it | new durable `webhook_outbox.claimed` flag: the consumer (`goat2-host-scheduler` `runner/webhook.rs`) calls `claim_webhook` in one gateway transaction before admitting; under a fence an unstarted row can not be claimed; the export drains on `claimed_webhook_rows` |
| P1 a retryable failure left a pending admission whose row the fence hid, so the export drained forever | rows already claimed stay visible to the consumer under the fence and keep retrying; only unstarted rows are held for the transfer |
| P1 an ordinary re-registration under a fence kept the fence, so retirement deleted the replacement | `upsert_webhook_endpoint`, `update_webhook_held` and `delete_webhook_endpoint` refuse a fenced webhook (`TransferFenced`); `retire_exported_webhook` is idempotent and refuses an endpoint without its fence |
| P1 no durable source recovery | source journal `webhook-export-<transfer_id>.json` (`Fenced` -> `Exported` -> `Retiring` -> `Retired` / `Aborted`), written before the fence; boot recovery retires (target live at old + 1), aborts (binding back at the old epoch, out of the hold) or keeps the fence; `Retiring` finishes across both databases |
| P2 the disabled check ran only on the preliminary snapshot | the final snapshot is re-checked (abort + `TaskDisabled`) and the target refuses a disabled bundle |
| P2 any connect error counted as a stale socket | only `ConnectionRefused` removes the socket; other errors propagate |

Round 3 was requested on `c69679b65b` (the lane brief says to continue the review until 0 P0/P1) and the reviewer
declined it: AGENTS.md "Review rules" and `docs/lanes/PART1.md` "Fast merge" item 4 allow at most two rounds ("No
third round: if round 2 still finds a P0/P1, split off and merge what passed, and send the owner the open item").
It confirmed `c69679b65b` is the round-2 fix, `git diff --check` is clean and no forbidden path is touched, and gave
no verdict on it. The lane did not start a fresh reviewer to get around the rule; the open item went to the owner.

Lead verification of the round-2 fixes on `c69679b65b` (observed): `goat2-host-gateway` 86 passed (incl.
`claims_serialize_with_the_export_fence`, `fenced_endpoint_can_not_be_replaced_and_retirement_is_idempotent`);
`goat2-host-bot --lib auto_hub` 78 passed (incl. `export_waits_for_an_in_flight_source_delivery`,
`source_exports_are_reconciled_at_boot`, `disabled_bundle_is_not_imported` and the archive tests);
`goat2-host-scheduler gateway_webhook` 2 passed (the real consumer through `claim_webhook`); clippy on gateway,
scheduler and host-bot `--all-targets` clean; `cargo check -p goat2-host --all-targets` ok; fmt clean;
`pnpm check:ratchets` exit 0; layers ok; discipline 0.

Risk note for the owner decision: every round-2 finding is on the source side of the opt-in portable transfer. In
Stage 1 production that path can not start: the relay adapter answers `relay_unavailable` before any fence or journal
is written, and `portable_webhooks` defaults to false. The parts round 2 confirmed (edge, listener, contracts, relay
edge, target ordering, redaction) do not depend on it.

## PR #6402 verifier round (hub, 2026-12-18)

Reported (hub thread, BOT-VERIFIER-ASTRA on `40d6d45cdb`): the hub published the bundle as PR #6402. Its standing
verifier passed 50 existing tests and the relay boundary, and found four source-transfer P1s by probe plus a
Wire Budget CI failure (run 50318549599). Fixed in a follow-up commit on top of `40d6d45cdb` (no rebase):

| Finding | Fix | Red -> green |
|---|---|---|
| P1 a re-export whose relay hold failed released an `Exported` fence, so source and activated target both held the row | `abort_export` releases only a `Fenced` journal (no bundle left); an `Exported` fence stays on any local failure | `reexport_hold_failure_keeps_the_exported_fence` |
| P1 a late abort after the target activated released the fence | `abort_portable_export` takes the relay: `Fenced` aborts locally, `Exported` only on proof (binding back at the old epoch, on this source node, out of the hold, not expired) | `late_abort_after_target_activation_is_refused` |
| P1 recovery aborted when another node was active at the old epoch | the export journal records `source_hub_node_id`; recovery aborts an `Exported` export only through the same proof; a `Fenced` one aborts locally | `recovery_does_not_abort_for_another_node_at_the_old_epoch` |
| P1 pre-upgrade outbox rows migrated as unstarted | the migration adds `claimed` and marks existing rows started in one transaction; the export also refuses (`Draining`) while any snapshotted row has a source admission | `legacy_outbox_rows_migrate_as_started`, `export_never_carries_a_row_with_a_source_admission` |
| CI `every_get_route_is_wire_classified`: `/healthz` and `fallback:not_found` of the isolated listener unclassified | both classified `Exempt` with reasons, like `/health` | the test failed with the entries removed (4 lines unclassified) |

Each red run disabled the guard in place and ran the named test (all failed), then restored the file; the
green runs are listed in the hand-off report.

## Integration merge with goat2 after #6369 (W1-F) and #6383 (W1-A) (2026-12-19)

One merge of `origin/goat2` `96ba69dc85` (the hub named `a1850f41f3` "or latest") into the branch on top of
`b017881b4d`, no rebase. Conflicts: `goat2-host-gateway/Cargo.toml` (one `axum`), `goat2-host-gateway/src/lib.rs`
(`edge`, `isolated_webhook_listener`, `outbound_webhooks`, `transfer` all kept), `scheduled_tasks/mod.rs`
(`webhook_transfer` and `ws_webhooks` both kept). Integration changes in the same merge commit:

- W1-A auth schemes (`BodyHmac`, `StandardWebhooks`, `BearerOrPathSecret`, stored as `scheme` plus `auth_mode`):
  the transfer reads `auth_mode` when it loads an endpoint, keeps it in the staged record and writes it on
  activation; the bundle's `WebhookSchemeTransfer` carries the three new schemes. Test
  `transfer_keeps_every_auth_scheme`.
- W1-A capture mode and stored requests: `capture_mode` travels in the schedule JSON; the snapshot now also carries
  the `webhook_capture_arms` time and each delivery's stored request (the five `request_*` / `rendered_prompt`
  columns), imports them, and rollback removes the arm row. Test
  `capture_mode_and_stored_requests_survive_the_transfer`.
- W1-A added a second enqueue path (`enqueue_webhook_with_replay_expirations`, used by verify) without the transfer
  fence and with the old `CorruptData` for a full outbox: the merged tests caught a fenced source storing a new
  delivery. It is now the one guarded path (fence -> `TransferFenced`, caps -> `OutboxFull`) and
  `enqueue_webhook` delegates to it.
- W1-A boot reconcile and routine writes (`gateway_sync.rs`) register an endpoint for every webhook task, which
  would give an inert imported task an endpoint and make activation refuse it as live outside the transfer. The
  routine sync now leaves a webhook this node is importing (staged rows or a target fence) to the transfer. Test
  `routine_sync_leaves_an_importing_webhook_to_the_transfer`.
- `WebhookGatewayError::MissingSecret` (W1-A) maps to a retryable 503 at the edge, as the host ingress answers it.

## Delta review of the integration merge and its fixes (2026-12-19)

Astra 6.3 (high, default tier) reviewed the merge commit `eba1c80bb5` against both parents and returned
CHANGES_REQUIRED with five P1 findings. The fixes are one follow-up commit on top of the merge (no rebase).

| Finding on `eba1c80bb5` | Fix | Red on `eba1c80bb5` -> green |
|---|---|---|
| The task part of the bundle carried `webhook_token` (the URL token) in plaintext next to the sealed gateway secret | Export removes the token from the task and seals it to the target separately (`sealed_url_token`, associated data labelled `url-token`, so neither sealed part opens as the other), and `validate` refuses a bundle whose task carries a token, and staging opens it before writing anything and imports the task with it | `the_url_token_travels_only_sealed_and_is_restored_on_the_target` failed (token in the bundle JSON), and `a_sealed_url_token_and_the_sealed_secret_are_not_interchangeable` |
| Boot runs the routine sync (`gateway::production`) before transfer recovery. A target crash after the task import and before gateway staging let it register an endpoint for the inert import, and a source crash between gateway retirement and task deletion let it register the retired endpoint again | The target takes its gateway fence (`fence_webhook_for_import`) before the task import, so the routine sync leaves the webhook to the transfer and recovery rolls it back, and retirement keeps the fence as a `retired` tombstone, so no registration succeeds until recovery deletes the task (a later import of the webhook replaces the tombstone) | `a_target_crash_between_task_import_and_gateway_staging_is_left_to_recovery` and `a_source_crash_between_gateway_retirement_and_task_deletion_recreates_nothing` failed (endpoint registered), and the crash is injected with a SQLite trigger |
| Owner writes (update, token rotation, delete) committed during a transfer, before the endpoint sync noticed the fence | A transfer lock in `scheduled-tasks.sqlite` (`webhook_transfer_locks`). The source takes it before the gateway fence, the target's import inserts it in the import transaction, activation drops it in the enabling transaction, and abort, rollback and retirement drop it. `update_task`, `delete_task`, `delete_tasks_by_bound_thread` (as a whole) and `set_webhook_token` check it in the statement or transaction that writes, so SQLite orders every owner write against the transfer taking the lock, and refuse with `Conflict` | `owner_writes_and_requests_are_refused_while_a_transfer_owns_the_webhook` failed (update committed), and `a_transfer_lock_refuses_owner_writes_until_it_is_released`, `an_import_is_held_until_activation_hands_it_to_the_owner`, `an_aborted_export_releases_the_task_for_owner_writes` |
| Owner test and replay requests (`GatewayRoutineSync::enqueue`) reached the target outbox while it was quarantined, because its fence was only taken at activation | The import fence taken before the task import covers this, because the transactional enqueue refuses every request for a fenced webhook with a retryable 503 | the same ownership and target-crash tests (an owner test during quarantine) |
| Gateways kept cached endpoints. A retired endpoint kept verifying, and an endpoint activated by a transfer did not resolve through the cached scheme check of the URL-secret route | With a store, `verify_delivery`, `get_scheme` and `get_config` refresh the endpoint from the store first (a missing endpoint is dropped and answers 404, a stored one replaces the cached config and secret, an uncached one loads with its replay keys), and a secret-less `sync_endpoint` uses the stored secret | `cached_endpoints_follow_the_store_after_activation_and_retirement` failed (activated endpoint unresolved), and `a_secret_less_sync_uses_the_stored_secret_of_an_uncached_endpoint` failed with `MissingSecret` |

Two existing gateway tests changed their expectations. After retirement the fence reads `("t1", "retired")` and
re-registering the retired id is refused, and a second gateway over the same store now sees another gateway's
endpoint at once (`get_config` follows the store).

### Round 2 of the delta review on `81de0060dd` (CHANGES_REQUIRED, five P1s)

Astra 6.3 (high, default tier, same conversation) confirmed the five round-1 fixes and found five more gaps between
the commits of the two databases. `AGENTS.md` allows at most two review rounds, so these fixes are coordinator-verified
(failing-first tests and the fresh gates below) and are not reviewed again.

| Round-2 finding | Fix | Red on `81de0060dd` -> green |
|---|---|---|
| Activation dropped the target task lock before gateway promotion, so a token rotation or delete in that window committed while the still-fenced gateway skipped it | `activate_imported_webhook_task` only enables the task. `finish_activation` releases the lock after `promote_webhook_outbox_staging`, and a replay enables again under the same lock | `the_target_task_stays_held_until_promotion_finishes` failed (rotation committed) |
| Rollback dropped the gateway fence before deleting the imported task, so a crash in between let the boot routine sync register the inert endpoint and left the task locked | `recovery::rollback` deletes the task first (under the transfer lock) and drops the gateway fence and import last | `rollback_keeps_the_fence_until_the_imported_task_is_gone` failed (endpoint registered) |
| A source export could land between an owner write's task commit and its gateway sync and pair the new URL token with the old gateway credential | `owner_webhook_writes(data_dir)` is one lock per data directory, held by `ScheduledTaskService` from commit through gateway sync and by the export while it takes the task lock and the gateway fence | `an_export_waits_for_an_owner_write_to_reach_the_gateway` failed (old secret with new token), 30/30 green runs after the fix |
| A retry of a partly staged transfer with a different snapshot marked the journal rolled back but left the first attempt's task and lock | A conflicting import whose task this transfer holds is rolled back like recovery does, and any other task is left as it is | `a_conflicting_retry_cleans_up_this_transfers_own_import` failed (import left behind) |
| Rollback deleted by task id and creation time, so a stale replay could delete a newer import of the same generation | `delete_task_generation` deletes only a task this transfer's lock holds, and is a no-op otherwise | `a_stale_rollback_never_deletes_a_newer_import` failed (newer import deleted) |

Open P2 from round 2, left for fix-forward: `get_scheme` (used before verification by the URL-secret route in
`goat2-host-core/src/gateway/mod.rs`) now reads the store on the async ingress task. Moving that lookup into the
blocking verification step needs an edit to that handler beyond the one-line hook this lane may make there.

## PR #6402 verifier round on the goat2 merge 49fdd79e21 (v5, 2026-12-19)

The hub merged `origin/goat2` `c878475c3d` (with #6401, B-06) onto `c8f7863e67` as `49fdd79e21`. Its verifier found
two P1s, fixed in one commit on top.

| Finding | Fix | Red on `49fdd79e21` -> green |
|---|---|---|
| B-06 keeps a routine's routing (semantic filter, delivery mode `post`) in its own column `webhook_routing_json`, and the transfer snapshot and import left it out, so a post-only or filtered routine became a plain `run` routine on the target | `WebhookTaskSnapshot.routing` is read in the snapshot transaction and written in the import transaction. An identical retry must also match the routing. `validate` refuses routing that is invalid, not normalized, or the default spelled out, and an unreadable source column fails the snapshot | `webhook_routing_survives_the_transfer`, `a_retry_with_other_webhook_routing_is_refused`, `an_unreadable_webhook_routing_fails_the_snapshot` and the end-to-end `webhook_routing_survives_export_stage_and_activation` failed. `an_invalid_webhook_routing_is_never_imported` was added with the fix |
| A URL-token rotation whose gateway sync failed leaves the endpoint on the old token, and a later export paired the new token with the old credential | Before sealing, the export checks that a URL-token routine's URL-token endpoint holds exactly its token, and that a signed routine has no URL-token endpoint. Otherwise it aborts (fence and task lock released, journal `Aborted`) with `EndpointOutOfSync`, and saving the routine again lets the next export through. A signed routine's own secret is not compared with the token | `an_export_refuses_a_url_token_routine_whose_endpoint_is_out_of_sync` failed (inconsistent pair exported) |

The routing change took `webhook_transfer.rs` over the 1000-line ratchet, so its transfer-lock section moved to
`webhook_transfer_locks.rs` (same public functions, re-exported).

### Follow-up (v6): the check in both directions

The verifier found the reverse case of the v5 endpoint check. A routine switched from a signature to a URL token,
whose gateway sync failed, kept its signed endpoint, and the export let that pair through. The export now
requires the endpoint kind the routine sync registers, in both directions. A URL-token routine needs a URL-token
endpoint holding its token, and a signed routine needs the HMAC endpoint of its own scheme (`hmac` also accepts
the older `standard` kind). Signed secrets are still not compared with the token. The test fixture's routine now
carries the GitHub signature matching its GitHub endpoint, and the tests about URL-token routines use
`World::with_url_token_routine` (a URL-token routine with its own URL-token endpoint).
`an_export_refuses_a_routine_switched_to_a_url_token_whose_endpoint_is_still_signed` failed on `e588e1df52` (the
bundle carried the GitHub scheme for a URL-token routine) and passes with the fix.

## Final alignment merge with goat2 64ab4253c5 (v7, 2026-12-20)

One `--no-ff` merge of `origin/goat2` `64ab4253c5` (including #6374 B-15 and #6812) into `f53877c6e3`, no
rebase. Conflicts were all additive and were resolved by keeping both sides:
- `goat2-host-gateway/src/lib.rs` keeps `bot_api` (goat2) and `edge` and `isolated_webhook_listener` (B-02).
- `auto_hub.rs` keeps the `voters` module (goat2) and `webhook_transfer` (B-02).
- `scheduled_tasks/mod.rs` keeps `ws_app_events` (goat2) and `webhook_transfer` (B-02).
- The `gateway.sqlite` schema keeps the transfer staging and fence tables and goat2's `webhook_signature_proofs`.
- The `scheduled-tasks.sqlite` schema keeps `webhook_transfer_locks` and goat2's `webhook_secret_rotations`.
- `outbox.rs` keeps `claim_webhook` and `claimed_webhook_rows` (B-02) and `delivery_signature_verified` (goat2).
- `service.rs` keeps goat2's new fields (`data_dir`, app event wake and catalog) and the shared
  `owner_webhook_writes` lock.
- `Cargo.lock` keeps `hkdf` (B-02) and `jiff 1.1.1` (goat2), and the client-runtime test file keeps both tests.

Integration changes in the merge commit:
- goat2's guarded enqueue gained a `signature_verified` argument. `enqueue_webhook` (owner tests, replays, the
  CLI) passes `false`, as goat2's own version stored no proof.
- Retirement also deletes the signature proofs of the outbox rows it removes. Transferred rows reach the target
  without a proof, which reads as unverified. Only app event routines read proofs, and they never listen on a
  routine's endpoint.
- The signing-secret rotation last applied to a routine (`webhook_secret_rotations`, W2-B09) travels in the
  snapshot (`applied_secret_rotation`), is written in the import transaction and must match on a retry, so a retry
  of that rotation request on the target is answered as already applied.
  `the_applied_secret_rotation_survives_the_transfer` failed before the change and passes after it.
- goat2's secret rotation already takes the owner-write lock an export holds, refuses at the gateway fence on the
  source, and is refused by the transfer lock on the target. It needed no change.

## Open Gaps

1. Stage 2 (after P3-D): serve `webhook_ingress` from the relay listener, implement `HubUplink` over the Pen framing
   and the Hub-side handler calling `gateway::edge::handle_edge_delivery`, wire the relay entitlement and node-key
   lookups, and replace the Auto-Hub `Stage2RelayUnavailable` adapter and the peer-key lookup with live ones.
2. `publicWebhookBaseUrl` as a persisted `person_only` owner setting (contracts, settings registry, Settings UI).
3. URL secret segment: endpoints cannot declare a URL secret yet, so the Hub refuses deliveries carrying one.
4. P2 from the round-2 delta review: the URL-secret route's `get_scheme` store read on the async ingress task (see above).
5. P2/P3 notes for fix-forward: the Unix listener socket gets mode 0o600 right after bind (not before); the
   isolated listener keeps its own per-endpoint rate window, separate from the main router's; the sealed-secret
   code does not zero the X25519 shared secret after use.
