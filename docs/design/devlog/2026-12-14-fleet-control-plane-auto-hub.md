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
