# Bot Sprint W2-B09: mobile routine create/edit/delete, webhook rotation and React Native GenUI cards

Lane W2-B09 of the GOAT 2 Bot Gap Closure Sprint (backlog B-09), on macbookpro2. Base `origin/goat2`
`9c35331d72`, fast-forwarded to `113dd69ab9` (with #6354 gate scripts) before any edit.

## Goal

1. An owner phone can create, edit and delete routines on a GOAT 2 host, and rotate a webhook routine's URL token
   and signing secret, with the new secret shown once and never stored or replayed.
2. GOAT Bot chat (and thread replies) render declarative GenUI cards natively on mobile: no WebView, no
   network, every node, binding and intent, intents only from a person's gesture.

## Findings before the build (pinned at `113dd69ab9`)

- Webhook schedules are still refused on every create/update path (`Unshipped::WebhookSchedule`,
  `crates/goat2-host-core/src/core/commands/execute_11_13.rs` create/update, MCP
  `crates/goat2-host-mcp/src/mcp/call_pipeline/validate.rs`). A routine's webhook secret is a SHA-256 digest
  plus a URL token in its row (`crates/goat2-host-ports/src/scheduled_tasks/edit.rs`), not a secret-store
  reference, and no gateway endpoint is registered for routines. Rotation therefore applies to webhook routines
  already in the store, and the approved journal was adapted to that storage model (below).
- Phone tampering with `gate_script`/`gate_timeout_ms` or a signature `secretRef`: the closed frames
  reject unknown fields, gate fields stay local-UI only in the phone policy, and webhook schedules are refused, so
  a phone can never name a host secret. Proven by tests instead of adding parallel guards.
- Host `WorkspaceReadFile` (used by GenUI `open_file`) rejects absolute and traversal paths lexically and
  canonicalizes, but by design follows a workspace-relative symlink to a non-secret external file
  (`crates/goat2-host-assets/src/files/file_io.rs` "Read/write symlink asymmetry"). GenUI `open_file` goes
  through that same viewer path with the same scope and sensitive-path blocks as any file link a phone already
  opens. Strict canonical containment for every viewer read was left unchanged (it is a shipped policy for all
  clients); recorded as a deviation for review.

## What changed

### Contracts (L0)
- `ClientFrame::RotateScheduledTaskWebhookToken { reqId, clientRequestId, scheduledTaskId }` (closed frame),
  `RotateWebhookTokenResult { task, webhookSecretOnce?, secretAlreadyRevealed }` with a redacting `Debug`,
  `CommandValue.scheduledTaskWebhookRotation`, `HostStatus.mobileRoutineCrud`. Generated TS/schema re-blessed;
  round-trip fixture added.
- `packages/contracts`: `ScheduledTaskRotateWebhookTokenResult`; the rotate RPC returns it. Client guards:
  upsert, delete and rotate need `settings:write` (the stricter of the two host scopes).

### Host authorization (L5-L6)
- `PhoneFramePolicy::OwnerScopes`: owner-lineage pairing (`PhoneTrustLevel::Owner`) holding every listed
  scope; a temporary web session never passes. `phone_frame_allowed_for_grant` checks the live trust level.
- Create, delete, rotate and any update beyond `enabled` need `OwnerScopes(["orchestration:operate",
  "settings:write"])`. Enabled-only updates keep `orchestration:operate`. `gateScript`/`gateTimeoutMs` (set or
  cleared) stay `LocalUiOnly`. Every field is destructured (no `..`) on create and update.

### Once-only, crash-recoverable rotation
`crates/goat2-host-ports/src/scheduled_tasks/pending_rotations.rs`:
1. journal `PendingRotation { clientRequestId, taskId, newSecretDigest, oldSecretDigest, createdAtMs }` in
   `<dataDir>/secrets/pending-rotations.json` (owner-only, written whole and renamed; digests only);
2. store the new token and secret digest in one row update;
3. the admission records the scrubbed receipt (`webhookSecretOnce` absent, `secretAlreadyRevealed: true`) in
   the durable receipt store and the in-memory cache, and concurrent waiters get the scrubbed reply;
4. only then the journal entry is cleared and the minting caller alone gets the live secret.
Case A (crash before step 2): orphan entry dropped, the retry rotates once. Case B (crash after step 2): the retry
finishes without a second secret. Case C (repeat after step 3): the durable receipt answers scrubbed, also after
a restart. An unreadable journal fails closed without rotating.

### Client runtime and mobile
- `packages/client-runtime`: upsert maps to `create_scheduled_task`/`update_scheduled_task` (never gate
  scripts or fresh sessions; a webhook trigger is sent bare and the host refuses it), delete and rotate map to their
  frames; the secret is never put into the live list. Routine writes left the phone local-only RPC list.
  `goat2.mobileRoutineCrud` waits (bounded) for the first host status instead of answering null for good.
- Mobile Settings > Scheduled tasks and the bot's routines unlock create/edit/delete/rotate when the host reports
  `mobileRoutineCrud` and the phone holds `settings:write`; older hosts keep the operational-only UI. New
  routines on GOAT 2 hosts do not offer the webhook trigger. A rotated secret shows once in an ephemeral sheet
  (`WebhookSecretOnceSheet`, component state only). The bot routines' Edit opens Settings > Scheduled tasks over
  the chat through the home's existing `onOpenSettings`.
- GenUI: `apps/mobile/src/features/genui` renders all 22 node kinds, 5 bindings and 8 intents with semantic
  tokens only; grids clamp to 2 columns under 380pt; targets are at least 48pt. Intents fire only from presses;
  command proposals fill the composer through its revisioned `draft()` and never run. A card disables an intent
  its screen cannot carry out (no dead buttons in thread replies). Per message at most 8 cards and 256 KiB of card
  source; beyond that a card is a plain code block. A final reply whose card no longer parses drops the streaming
  preview at once. The parser caps card source by UTF-8 bytes, as Rust does.

## Ratchets
`host-core-src-lines` is at its cap on the base, so the journal, the scrub (`SecretOnce`), the rotate command
and a shared task-id validator live in `goat2-host-ports`; host-core is net zero lines. Frontend layers: GenUI is
imported through its barrel, the secret sheet lives in the settings feature, and no allowlist entry was added.

After merging `origin/goat2` `9eb862cf8a` (merge commit, no rebase, no conflicts) `pnpm check:ratchets` is red
for reasons this lane does not touch, and the same on `origin/goat2` alone:
- `perf-guards`: a new `sqlite-wal-missing-pragmas` site in `crates/goat2-client-cache/src/sibling_store.rs`, a
  new `mobile-unbounded-keepalive-atom` site in `apps/mobile/src/native/projectChipIconStore.ts`, and two stale
  allowlist entries (`ProjectChipIconImages.tsx`, `packages/client-runtime/src/goat2/shellProjection.ts`).
- `host-core-src-lines`: 91,506 against a cap of 91,495 with this lane's three host-core files reverted to the
  base; with them the count is 91,505 (this lane is -1).

Every other step (MCP catalog, feature index, unwired seams, the other 55 ratchets) passes. Neither ceiling was raised.

## Delegation
- GenUI renderer: Kimi 3.1 (k3.1-pro, high).
- Mobile routines UI: assigned to Grok 4.7; its provider refused with HTTP 402 (usage balance exhausted), so the same
  brief ran on Kimi 3.1. The lead fixed: a capability race (null read before the first host status), dead GenUI
  intent buttons in threads, a React Compiler bailout, an import cycle, frontend layer violations and the
  bot-routines navigation import.

## Verification (fresh on this branch)
Numbers for the final head are in the PR description. Red-first: with the admission scrub disabled, the rotation
integration test failed because a repeat replayed the plaintext secret; the UTF-8 card cap test failed on the
UTF-16 check.


## Independent C-gate (Astra 6.3, high, default tier)

- Round 1 on `8d7eae9fc9`: FAIL, 8 P1. Team-routine prompts from phones; rotation replies missing from the
  phone redaction; a later rotation erasing an earlier unreceipted swap's journal entry; model and workspace choices
  silently dropped; renames overwriting team definitions with the redaction placeholder; GenUI `open_file` through
  a URL-capable link handler; fallback fences a card could close; the card budget resetting across folds. Fixed in
  `099bfe107f`.
- Round 2 on `099bfe107f`: FAIL, 5 P1 (3 closed). Phone binding changes on existing routines; a reused rotation
  request id on another routine; edits diffed against a newer poll instead of the editor's loaded task; `~` paths;
  fold budgets counted on raw text. Fixed in `688418ca7e`.
- Round 3 on `688418ca7e`: FAIL, 2 P1. A rotation conflict on another routine was recorded under the request id,
  so the owning request's retry conflicted; fold budget counting recursed without a bound (3,200 nested folds threw).
  Fixed in `61154a3d18`: the conflict is answered unrecorded, counting stops at 8 nested folds.
- Round 4 on `61154a3d18`: FAIL, 1 P1. The routine lookup and kind check ran before the ownership check, so a
  missing or non-webhook target recorded another refusal under the request id. Fixed in `b07e25404c`: ownership is
  checked before validation and lookup, and a journal-read failure is answered unrecorded too.
- Round 5 on `b07e25404c`: FAIL, 1 P1. A temporary bot-write freeze (`brain_fenced`) refused the retry of a
  bot-bound rotation that had already swapped, and the refusal was recorded under the request id, so the retry
  still failed after the thaw. Fixed in `65c371203b`: no rotation refusal is recorded in the receipt store or the
  in-memory dedupe (each refusal means nothing rotated); freeze enforcement is unchanged.
- Round 6 on `65c371203b`: PASS, 0 P0/P1. The freeze/thaw regression, all 4 `bot_writes` tests, 9
  `pending_rotations` tests and 2 `ws_webhook` integration tests passed on a rebuild from the pinned source.
  P2 (fix forward, not blocking): after a successful swap whose receipt write fails, the same process can replay the
  cached `unknown_outcome` until eviction or restart; the journal survives, so crash recovery and the once-only
  secret still hold.
- Accepted as is: the shipped viewer read policy that follows workspace-relative symlinks to non-secret files.

## Merge with W1-A webhook routines (#6383)

`origin/goat2` `96ba69dc85` (with #6383 at `a1850f41f3`) merged into the branch once, without rebase. The
merge had 20 conflicting files; most were additions on both sides. The decisions:

- **Two rotations, kept apart.** #6383's `rotate_webhook_token` rotates a routine's URL token at the desktop
  (phones: local-UI only, as #6383 decided). This lane's `rotate_scheduled_task_webhook_token` now rotates only
  a signed routine's signing secret and leaves the URL token alone; a routine authenticated by its URL token
  alone is refused (`invalid_request`) before anything is journalled. On the RPC side,
  `scheduledTasks.rotateWebhookToken` is back to #6383's URL rotation (`ScheduledTaskMutationResult`,
  `orchestration:operate`, local-only on phones) and the once-only secret moved to a new
  `scheduledTasks.rotateWebhookSecret` (`ScheduledTaskRotateWebhookSecretResult`, `settings:write`).
- **Shared guarded gateway sync.** `ScheduledTaskService::rotate_webhook_secret` takes #6383's routine write
  lock, gives the live gateway the new secret through the installed `WebhookEndpointSync` first, and only
  then stores the digest, so a rotation that reports success never leaves the gateway on the old secret. A
  gateway refusal leaves the routine and the journal unchanged; a crash between the two steps is Case A (the
  retry rotates once and the gateway takes the retry's secret). Standard Webhooks routines get a `whsec_`
  base64 secret, other schemes 64 hex characters.
- **Mobile webhook refusal at the phone boundary.** With `Unshipped::WebhookSchedule` gone, `phone_frame_policy`
  itself makes `create_scheduled_task` and `update_scheduled_task` with a webhook schedule (any signature,
  secret or `secretRef`) local-UI only.
- **Mobile UI.** On a GOAT 2 phone the webhook section offers "Rotate signing secret" for signed routines and no
  rotation for URL-token routines; GOAT 1 hosts keep "Rotate URL". Five strings were added to all nine
  catalogs and the stale "Rotate the URL and copy its new signing secret from Edit." was replaced.
- **Streaming chunks (#6378).** Retained settled chunks keep the one GenUI budget per message; the budget cache
  shares the chunk cache bound and is cleared on a memory warning.
- Generated contracts were re-blessed; the four GenUI JSON Schema 2020-12 files are byte-identical to `e3132ec93c`.

Red-first: with the gateway sync removed from `rotate_webhook_secret`,
`the_gateway_takes_the_new_secret_before_the_digest_is_stored`,
`a_gateway_refusal_rotates_nothing_and_the_retry_rotates_once` and
`a_signing_secret_rotation_is_live_on_the_gateway_at_once` (real gateway: the new secret was
`RejectedInvalidSignature`) failed; all pass with it.

The `goat2-host` integration tests open the host without the HTTP server, so no gateway sync runs there; gateway
liveness is proven by the `goat2-host-ports` test against a real `WebhookIngressGateway`.

Astra round 7 on the merge `3e07c9f7f9`: FAIL, 2 P1. (1) A rotation that swapped before its receipt was
classified by digest, so a later desktop secret change (#6383 `update_task`) made its retry look like an orphan
and mint again over the desktop's secret. (2) A store failure after the gateway took the secret dropped the
journal entry, and `update_task`'s capture bookkeeping could fail after the digest committed. Fixed in
`df1dcebbd2`: the routine records the applied rotation's request id in `webhook_secret_rotations` (keyed by
routine, deleted with it) in one transaction with the digest (`ScheduleStore::apply_webhook_secret_rotation`,
which skips the capture bookkeeping); classification reads that id; classify, journal, gateway sync and the
store transaction all run under the routine write lock; a failure after the journal write keeps the entry.
Red-first: `a_desktop_secret_change_after_a_swap_never_makes_the_retry_mint_again` minted again on
`3e07c9f7f9`. P2 left as fix-forward: the pre-existing client adapter shows a made-up `/webhooks/<id>` path when
a phone gets no `webhookPath` (`packages/client-runtime/src/goat2/scheduledTasksMethods.ts`).

Astra round 8 on `df1dcebbd2`: FAIL, 1 P1. The rotation wrote back the whole routine row from its snapshot taken
before the gateway sync, and the scheduler's capture and dispatch writes take only the store lock, so a consumed
capture could be re-armed or a committed firing erased. Fixed in the next commit: inside its `BEGIN IMMEDIATE`
transaction the store re-reads the routine, changes only the digest, the signature's secret-set flag and
`updatedAt`, and returns the stored row. Red-first: `a_scheduler_write_during_the_gateway_sync_survives_the_rotation`
(a write through a second SQLite connection during the sync) lost `runCount` on `df1dcebbd2`.

Astra round 9 on `f43e4ae780`: PASS, 0 P0/P1 (two-connection WAL probes kept a consumed capture, a running
status, the run count and the binding; rollback, busy refusal and retry confirmed; no inverse lock order). P3 left
as fix-forward: when the store's maintenance counter is due, its passive checkpoint runs inside the rotation's
transaction, reports locked and is skipped. `be50e22954` after the review only satisfies `clippy -D warnings`
(`result_large_err` allowances with reasons as elsewhere in the crate, a test type alias, no needless borrow, and
`settle` returning early with `?`, same behavior).

Verification on the merged head: Rust `goat2-contracts` (185 lib tests, generated 7/7), `goat2-host-ports` 415,
`goat2-host-ws` 546 (1 ignored), `goat2-host-core` 657 of 658 with 1 ignored after three load-timeout tests
(`external_mcp_session_tests`, `owner_context_mentions_tests`, unrelated to this lane) passed when run alone;
`goat2-host` `phone_ws` 25, `mcp_schedule` 14, `admission` 24; `clippy --all-targets -D warnings` on the five
touched crates and `cargo fmt --check` clean. TypeScript: contracts 1,102, client-runtime 5,160, `@goat2/client`
2,635; typecheck mobile, client, client-runtime and contracts.

Final merge: `origin/goat2` `66f4b5bd43` merged once (no conflicts). With the fleet hub's approval the web demo host
(`apps/web/src/host/fake-host/commands-forge.ts`) answers `rotate_scheduled_task_webhook_token` as not available,
like #6383's webhook frames, so `pnpm -r typecheck` exits 0. The merged base raised the count of production Rust
files over 1,000 lines past its ceiling with this lane's additions, so the routine write policy moved to
`crates/goat2-host-ws/src/ws/phone_policy_routines.rs` (the main match still names each frame; the helper
destructures every field and refuses anything else) and the signing-secret rotation to
`crates/goat2-host-ports/src/scheduled_tasks/service_rotation.rs`; `pnpm check:ratchets` exits 0 with no ceiling
raised. On this Mac, `clippy -D warnings` also reports macOS-only unused `mut` in upstream files the branch leaves
unchanged (`crates/goat2-host-kit/src/pid_wake_guard.rs` from #6482,
`crates/goat2-host-core/src/mcp/remote_dispatch/ui_start.rs` from #6520); `--no-deps --keep-going` shows no other
site.

## Simulator evidence

`NEEDS_LOCAL_SIMULATOR_PROOF`. Xcode 27 and `GOAT Dev iPhone` are present on the lane machine, but
`apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh preflight ios` exits 3: the Rust targets
`aarch64-apple-ios` and `aarch64-apple-ios-sim` are not installed, and installing toolchain pieces is owner-only
(AGENTS.md section 9). Without goat-pen-rs the Dev app cannot pair with the isolated GOAT Dev host, so no populated
screen can be captured here. The paired E2E seed now ends the GOAT Bot conversation with a GenUI card
(`scripts/lib/mobile-e2e/fixtures.ts`), so `node scripts/mobile-paired-e2e.ts --platform ios --open-bot` shows a
live card. Routine Create shows with `--route settings/scheduled-tasks/new`. The one-time secret sheet needs an existing
signed webhook routine; since #6383 one can be created at the desktop (or over MCP) on the scratch host, after which
the phone's "Rotate signing secret" shows the sheet. The seed does not create one.

NOT RUN: Release Hermes simulator build, splash check and screenshots (blocked above).
NOT RUN: Android emulator (lidge-only builds).

## Owner requirements (relayed by the fleet hub)

- The RN GenUI renderer is pure presentation: it imports React, React Native, the app's text components, the copy
  helper, i18n and the pure `@goat2/client/genui` runtime, never a store. Card state lives in component memory and is
  never persisted; data arrives as props and callbacks. Thread replies (`AssistantMarkdownBlocks`) and GOAT Bot chat
  (`GoatBotMarkdown`) both use it.
- The card schema is JSON Schema 2020-12 in `packages/contracts-rs/schema/` (`GenUiCardSpec`, `GenUiNode`,
  `GenUiIntent`, `GenUiStateBinding`), generated from `crates/goat2-contracts/src/genui` and checked by
  `cargo test -p goat2-contracts --test generated`. It was not copied into the lifted `packages/contracts`, which
  would make a second source.
- No file overlaps with #6371 or #6410 (compared against this branch's diff from `origin/goat2` `5ff904673e`).
