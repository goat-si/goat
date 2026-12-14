# Automatic Fleet Hub and Bot Home

## Goal

Use existing Pen links to select the active conversation across rolling upgrades, preserve secondary histories, display the Hub's complete roster and move it safely on Hub changes.

## Baseline and decisions

Observed 2026-12-14 on branch `goat/81051a23`. Clean HEAD matched fetched `origin/goat2` at `b84fd89571f313db934613b5202f4dee31fba213`. Disk preflight and frozen pnpm installation passed.

Reported by the owner through the coordinator — an older local main shadows a live remote main. Inferred from `apps/web/src/host/cardSelectors.ts:84-112,163-195` and `apps/web/src/bot-home/poolMainBot.ts:183-239` at baseline. The existing bounded standby cannot prove complete migration. See the [design and verification matrix](../2026-12-14-fleet-control-plane-auto-hub.md).

The architecture consultation agreed on automatic bootstrap, one serialized initial assignment, retirement before learner activation, complete verified transfer, quorum and lease fencing. Incorporated the owner requirement for recent real chat activity across rolling upgrades, and addressed the reflection's late richer solo, founder availability and owner generation cases.

## Proof and remaining work

NOT RUN: implementation and release checks pending independent design audit.

First independent design audit of blob `eec77227758bd3df4c6c5596e9adb3e59e322363` failed with six P1s. Accepted all six. The amendment specifies a sealed one-operation adoption grant, deduplication import, inbound and outbound Raft checks, roster allowlisting, mapped main lookups and retained phone drafts. It tightens revision CAS and first-contact requirements too.

Observed baseline checks — 16 Web tests passed across BotChatPoolMain, poolMainBot and HubRoleControls. Chromium captured both themes for the disabled role and a local Bot Home fixture. The former rendered duplicate controls with React duplicate-key warnings. The captures establish only the baseline UI. Manifest layers passed for 65 crates.

The second design review closed the six findings and identified a new P1 on election after promotion. Accepted. Checked the pinned OpenRaft 0.10.1 single-entry membership API and specified durable joint acknowledgment before finalization. Added an A/B/C failure and recovery case.

Gate D-1 PASS, 0 P0 / 0 P1 from Codex gpt-6.3-astra high default on design blob `d7fcbe1b9c3ee80e4e74aee8a3a0fc4628bdff06`. The joint membership amendment resolved the remaining issue before any production changes. Baseline `cargo test --locked -p goat2-host-mesh --lib control_plane::tests::config_from_env` ran 2 and passed. The first filter `from_env` matched zero tests and was discarded.

## 2026-12-14 — Owner roster lifecycle

C4, shared worktree based on `024a416c230d0320251cce47311f510c0fee50ac`. Observed in GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510`, `apps/server/src/channels/ChannelBotProfiles.ts:33-43,63-73` preserves pending lifecycle steps and scopes lists by owner. The committed Raft mapping and revision are new.

The client projection in `crates/goat2-host-core/src/bot/commands/roster.rs` requires the installed local owner, matching Home, claim, reservation, format, node and authority. The raw local registry remains available to local management and export. Use `Host::roster_bots`, `roster_main` and `roster_bot` for fleet requests. Lifecycle publication preserves all unrelated entries in the applied map. The local archive receipt ties a removed key to the cluster, exact removal revision and session, including members renamed during an earlier move. A separate local admission ticket spans release of the transfer writer, sealing, the clean-only roster CAS and resealing. Purge requires prior CAS. Actor requests inside the operation share its writer.

Observed before publication on the baseline handler, an isolated Rust test of `list_bots_value` returned two profiles instead of one. The first integrated build stopped at a concurrent unresolved import in `core/commands/artifact_ui.rs`. Running the three focused tests against the pre-edit host-core test-support library confirmed the extra profile, an unauthorized archive and a missed creation revision. Rebuilding the library and rerunning those tests passed. The expanded harness passed five, including an unapplied learner and stale tombstone. The tests use a scratch host and actual automatic control node. A fixture now pins its host identity before binding the control record.

NOT RUN: multi-machine protected replication during a roster change, restart recovery of staged changes, and end-to-end Settings management on a separate origin. These require the integrated coordinator, transfer and client checks.

## Build and verification in progress

Implementation based on design commit `024a416c230d0320251cce47311f510c0fee50ac`.

* RED observed in the Web slice — six failures covering local and third-party collisions, invalidated owner reads, tray links and a stale send before React remount. The controls fixture rendered duplicate Hub sections with colliding React keys. The Mobile pass exposed a missing owner tuple at the channel gateway. The two new status contract tests initially dropped both fields.
* RED observed in the Raft and enrollment slices — fresh startup disabled, incorrect opt-out IO and premature joint finalization. The first combined two-host run timed out waiting for the secondary's owner after receiving membership. A subsequent run found an old physical main still selected at cutover. The automatic journal now archives the older profile, wakes the coordinator on format application and resolves the mapped owner. Selection and archive checks run separately.
* Observed on the working tree — `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:i18n`, `pnpm check:ratchets` after fixing baseline overages, and `python3 scripts/check-layers.py --manifests` passed. `pnpm --filter @goat/mobile test --maxWorkers=3 src/features/goat-bot/ BotsTabScreen` passed 1,495 in 160 files. 42 focused Web unit tests and six Chromium cases passed. Light and dark fixture captures show the originally disabled panel, the eligible switch, Current Hub and the selected main and member conversations.
* Reported by implementation leaves — `cargo test --locked -p goat2-control --quiet` passed 171 tests, control-plane mesh 28 and host control_plane_raft 5. Peer, remote dispatch and WS router runs passed 64, 45 and 44. The public status contracts and generated bindings passed focused checks. First isolated host-bot archive tests passed 8/8, including long history, claims, queued work and interrupted activation.
* Observed locally — the focused rolling-upgrade host-bot test passed in 38.72 seconds in a direct test build linked to this tree's Cargo dependencies. Two independent on-disk hosts and OpenRaft nodes ran through discovery, enrollment, Pool projection, full replication and an online one-voter change. The test substitutes in-process authenticated delivery. This is separate from proof over Pen.
* NOT RUN: final combined suites and exact-head audits. Local Release simulator tooling is absent. The remote baseline Release attempt was interrupted when a conflicting simulator job appeared. No simulator screenshot yet.
