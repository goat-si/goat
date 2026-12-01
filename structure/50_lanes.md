# 50 Lanes

All on this Mac's GOAT (project `/Users/jun/Developer/goat`), Codex instance, Opus 5.5 high, cxc-loop.
Merge locally into `goat2`, force-with-lease push.

| Lane | Branch / worktree | GOAT thread |
|---|---|---|
| A thread_store — **done for Part 1** (`13fd36b`); Part 2: small additive card fields only | `goat2_thread_store` | `mcp:a0b59ee4-1aa7-4348-87f7-ecb275b23ccb` |
| B engine_codex | `goat2_engine_codex` | `mcp:05e314f6-b3e5-4ade-bebb-861258209746` |
| C contracts — **done** (final report 2026-11-28; reopen for contract changes) | `goat2_contracts` | `mcp:628b0dd7-0b60-4332-9be9-0078ee058667` |
| D parity | `goat2_parity` | `mcp:6bee8c38-9aa4-4405-9f97-61e074c2998c` |
| E host | `goat2_host` | `mcp:663ab05e-dc52-42c8-8a14-ead499458bb8` |
| F ui | `goat2_ui` | `mcp:8c388538-1483-4d66-bcc7-d1851d79fbb0` |
| G desktop + Dev build | `goat2_desktop` | `mcp:c355676a-7fca-48ea-80ed-c6263699fd34` |

Separate: GOAT v1 startup-stall root fix + Nightly release, on mac-studio, thread
`mcp:0ff09b33-5f46-43e3-bcf5-24a070c1ca90` (branch `perf/startup-stall-root-fix` on `dev`).


> **Worktree paths (owner rule 2026-11-29):** the `~/Developer/goat2_<name>` paths below are the lanes' branch names only. New lanes get a **GOAT-managed worktree** created at launch (`workspaceStrategy worktree`, base `goat2`, GOAT's worktrees folder on that machine); work in the folder GOAT gives you. See AGENTS.md section 2.

## Part 2 lanes (wave 1, launched 2026-11-28 ~23:20 KST; rules: docs/lanes/PART2.md)

| Lane | Branch / worktree | GOAT thread |
|---|---|---|
| P2-A Claude driver | `goat2_engine_claude` · `~/Developer/goat2_engine_claude` | `mcp:d2687335-41f7-47cb-ac8d-72a2fcfdde85` |
| P2-B ACP driver + registry | `goat2_engine_acp` · `~/Developer/goat2_engine_acp` | `mcp:a075e047-c61d-4fe5-add6-a335ca44ca3e` |
| P2-S SDK helper (Cursor, OpenCode, Muse, Pi/OmO) | `goat2_engine_sdk` · `~/Developer/goat2_engine_sdk` | `mcp:c5d1ee21-481b-490f-8e7c-20a831758e76` |
| C contracts (continues: trait additions first) | `goat2_contracts` | `mcp:628b0dd7-0b60-4332-9be9-0078ee058667` |

Wave 2 (launched 2026-11-28 ~23:40 KST after host merge 635e915):

| Lane | Branch / worktree | GOAT thread |
|---|---|---|
| P2-E bot runtime (in goat2-host) | `goat2_bot_runtime` · `~/Developer/goat2_bot_runtime` | `mcp:6ea90504-b8ce-4448-9a30-82d756b5e19f` |
| P2-M providers UI | `goat2_providers_ui` · `~/Developer/goat2_providers_ui` | `mcp:28f74b44-8da9-4850-904d-47f6dd9311e0` |
| P2-F bot UI = lane F continues | `goat2_ui` | `mcp:8c388538-1483-4d66-bcc7-d1851d79fbb0` |
| P2-D parity = lane D continues | `goat2_parity` | `mcp:6bee8c38-9aa4-4405-9f97-61e074c2998c` |

## Machines (owner rule 2026-11-28 ~23:45 KST: this Mac was at load ~57 on 18 cores)

| Machine | Lanes | Notes |
|---|---|---|
| this Mac (`juns-macbook-pro`, M5 Max) | A store, B codex, C contracts, D parity, G desktop | G installs GOAT 2 (Dev) here; builds may run on mac-studio and rsync back |
| `mac-studio` (16 cores, 64 GB) | E host, F ui, P2-E bot runtime (`mcp:b9201259-20ae-419f-a056-b7d282998052` there), P2-M providers UI (`mcp:77dce1e5-4b6a-4b79-82fb-5f4ccbacd573` there) | E and F move at their next safe point |
| `macbookpro2` (15 cores, 48 GB) | P2-A claude, P2-B acp, P2-S sdk | move at their next safe point |

Remote thread ids replace the local ones after handoff (read with `goat_thread_read {host, threadId}`).
Each machine merges in its own `~/Developer/goat2`; the non-force push of `goat2` is the cross-machine lock.

Cross-machine messages: `mac-studio` and `macbookpro2` have the SSH alias `juns-macbook-pro-origin` for the origin Mac,
so a remote lane calls `goat thread.send {host: "juns-macbook-pro-origin", threadId}` to reach a lane still there; the
origin reaches remote lanes with `host: "mac-studio"` / `"macbookpro2"`.

### Remote thread ids after handoff (2026-11-28 ~23:46 KST; the old local threads stay but are idle)

| Lane | Host | Thread id there |
|---|---|---|
| E host | mac-studio | `mcp:8940ee3e-09a7-4da7-9ce1-9d103e794ff0` |
| F ui | mac-studio | `mcp:52414b93-5600-47e5-b235-c3c2f6cc79ce` |
| P2-E bot runtime | mac-studio | `mcp:b9201259-20ae-419f-a056-b7d282998052` |
| P2-M providers UI | mac-studio | `mcp:77dce1e5-4b6a-4b79-82fb-5f4ccbacd573` |
| P2-A claude | macbookpro2 | `mcp:bec49cbe-29a2-426a-b558-a1657206253b` |
| P2-B acp (+ ACP screen identity, Jun 2026-12-01 11:40: close `docs/gaps/acp-screen-identity.md`, widen `screen_capable_driver` per engine on evidence) | macbookpro2 | `mcp:5d3069d9-f333-401e-b574-2f7769420f44` |
| P2-S sdk | macbookpro2 | `mcp:4c976b5d-0958-4759-bb4b-6550df12a103` |

## Parts 3-5 planned lanes (2026-11-29; briefs `docs/lanes/PART3.md`, `PART4.md`, `PART5.md`; not launched)

Goal: when Part 5 is done, GOAT 2 (Dev) replaces GOAT v1 on `juns-macbook-pro` for daily coding (acceptance list:
https://goat2.lidgeai.com/prd/standalone). Order and gates: https://goat2.lidgeai.com/prd/roadmap#병렬-실행-순서.
Heavy-lane caps (Rust builds, Playwright): mac-studio 5, macbookpro2 4, juns-macbook-pro 3 (incl. existing lanes).
Part 1/2 slots already free: A store (Part 1-2 done), B codex (done), P2-A claude (driver + sign-in merged; only the
Dev Claude turn left).

| Lane | Branch · worktree | Machine | Wave / gate | GOAT thread |
|---|---|---|---|---|
| P3-C contracts | `goat2_contracts_p3` · `~/Developer/goat2_contracts_p3` | juns-macbook-pro | 1 (now) | `mcp:10b44c8e-ca0f-4d80-b876-37b05cff4e11` |
| C5 contracts = lane C | `goat2_contracts_p5` · `~/Developer/goat2_contracts_p5` | juns-macbook-pro | 1 (after step 3i) | lane C thread |
| R-L one server per machine | `goat2_lifecycle` · `~/Developer/goat2_lifecycle` | macbookpro2 | 1 (now) | `mcp:6f52e876-4295-414e-945b-78ea807eca76` |
| P3-T terminal + side chat | `goat2_terminal` · `~/Developer/goat2_terminal` | macbookpro2 | 1 (now; tab move after P3-C + P3-W) | `mcp:6108c262-d9a4-4ea0-a15e-6ee0cee0c1ee` |
| P5-W worktrees | `goat2_worktree` · `~/Developer/goat2_worktree` | mac-studio | 1 (now; card wiring after C5) | `mcp:5c96640d-331f-4fee-9ba1-88bff7c12648 (mac-studio)` |
| R-0 relay measure (light) | `goat2_relay_measure` · `~/Developer/goat2_relay_measure` | juns-macbook-pro | 1 (now) | `mcp:01eabaca-c497-426d-9d2e-81138b92e823` |
| P5-P projects | `goat2_projects` · `~/Developer/goat2_projects` | mac-studio | C5 (C5-1 f6b5399) | `mcp:23a1c524-e5ff-402f-aaf0-cdd50ff2e583 (mac-studio)` |
| P5-T thread actions | `goat2_thread_actions` · `~/Developer/goat2_thread_actions` | macbookpro2 | C5 (C5-1 f6b5399) | `mcp:a7c68e25-42bc-46be-80b6-2a8d62038804 (macbookpro2)` |
| R-C contracts = lane C | `goat2_contracts_p4` · `~/Developer/goat2_contracts_p4` | juns-macbook-pro | C5 | lane C thread (brief sent 2026-11-29 12:05 KST, starts after C5's remaining slices) |
| P3-K cursor | `goat2_agent_cursor` · `~/Developer/goat2_agent_cursor` | juns-macbook-pro | P3-C | `mcp:37802b11-f986-44dc-88ea-2bf846adb5f9` |
| P3-V secrets 0-2 | `goat2_secrets` · `~/Developer/goat2_secrets` | mac-studio (moved from macbookpro2: its disk was 1% free, 2026-11-29 11:05 KST) | P3-C | `mcp:06b858fe-38ed-4b06-aeb3-01faa598410d (mac-studio)` |
| P3-W right panel | `goat2_sidebar` · `~/Developer/goat2_sidebar` | mac-studio | P3-C (e701739) + lane F thread view (03c48d8, ca9776b) | `mcp:b5205b7a-8265-4cb0-aebc-53ff30b424ce (mac-studio)` |
| P3-R timeline additions | `goat2_timeline_render` · `~/Developer/goat2_timeline_render` | mac-studio | P3-C (e701739) + lane F thread view (03c48d8, ca9776b) | `mcp:2bda242e-c993-474d-841f-b3e0ebf8a9a5 (mac-studio)` |
| P5-S search | `goat2_search` · `~/Developer/goat2_search` | macbookpro2 | P5-T | `mcp:9d29b771-2047-4e02-864c-39bf878ab90a (macbookpro2)` |
| P5-K fork + merge back | `goat2_fork` (GOAT-managed) | pen-cc-05 (token-free, Kimi+Terra) | P5-W (stacked start) | `mcp:bf508493-b06d-45ef-a008-10fe5e6425f9` |
| P5-U coding UI | `goat2_coding_ui` · `~/Developer/goat2_coding_ui` | mac-studio | lane F thread view + P5-T | `mcp:37539ee4-23a9-43d7-99a8-d5a4c3d24d98 (mac-studio)` |
| P5-N notifications | `goat2_notifications` · `~/Developer/goat2_notifications` | mac-studio | P5-T | `mcp:92401bc1-9ebc-4a67-a194-57032d5326e4` (lidge) |
| P3-F files | `goat2_files` · `~/Developer/goat2_files` | lidge (moved from macbookpro2: full, 2026-11-29 18:30) | P3-W tab frame | `mcp:708a240a-48e7-42c5-8b9b-54acd0482eaf` (lidge) |
| P3-D diff + checkpoints | `goat2_diff` · `~/Developer/goat2_diff` | lidge (moved from macbookpro2: full, 2026-11-29 18:30) | P3-W tab frame | `mcp:5e03c884-e53f-4752-88d8-bed2ec4aaea1` (lidge) |
| P3-B built-in browser | `goat2_browser` · `~/Developer/goat2_browser` | mac-studio | P3-W + P3-K | `mcp:6b3202be-1bc9-4975-acd6-0f30445a5fee (mac-studio)` |
| R-E Fleet / Machines UI | `goat2_fleet_ui` (GOAT-managed worktree) | macbookpro2 (moved from mac-studio, at its 5-lane cap) | R-C | `mcp:57d1f727-1465-4a7c-b0f9-38b5bd055c7d` (launched 2026-11-29 23:05 KST) |
| R-D mesh (+ `pen/` import) | `goat2_mesh` (GOAT-managed worktree) | macbookpro2 | R-C + R-L | `mcp:4073ee0a-8b12-4f33-8b43-b74e2d5fd6d3` (launched 2026-11-29 23:05 KST) |
| P3-S `screen_run` + engines | `goat2_screen_run_relay` (GOAT-managed) | lidge (moved from pen-linux 2026-11-30 when pen-linux became CI-only; tab relay stage 2 merged `7e8435e`; stage 3 Electron adapter restarted 2026-12-01 11:50 for the CU push) | P3-V (stacked start) | `mcp:a906c856-35c9-4c58-950d-e8f0e3c6da4f` (lidge); old pen-linux thread `mcp:80222149-8438-4918-a885-1062c290653d` stopped |
| P3-A agents list | `goat2_agents_view` (GOAT-managed) | macbookair (token-free, TS only, Kimi+Terra) | P3-R (stacked start) | `mcp:ddb294b5-e194-487f-bcc1-099c83c2aa3c` |
| P3-G forge + PR + commit/push | `goat2_forge` (GOAT-managed) | pen-linux (token-free, Kimi+Terra) | P3-V (stacked start) | `mcp:4d3aff6d-a228-44fa-a4fa-7a610c16438d` |
| P5-M MCP for coding | `goat2_mcp_coding` (GOAT-managed) | pen-cc-04 (token-free, Kimi+Terra) | P5-P + P5-W (stacked start) | `mcp:14365884-aedf-4acd-b0bb-8e36904c12b3` |
| P3-U computer use | `goat2_computer_use` (GOAT-managed worktree) | pen-macmini (macmini-ts; moved from macbookpro2: load critical 3.6/core) | P3-S + P3-K (stacked start on goat2_screen_run b54ecde8, owner 2026-11-30 11:30; merges only after P3-S slice 1a lands) | `mcp:e2355117-b0a1-4b93-a90f-ba355b7ebdca` (macmini-ts, Opus 5.5 lead) · CU push (Jun 2026-12-01 11:40): rebase+merge driver bundling and slice 4a, then a real goat-cu `AppEngine` wired into production `HostOptions.app_engine` (E2 OKs `core/mod.rs`), Dev bundles the driver (lane G), acceptance 'tab + Keynote in one cell' on juns-macbook-pro |
| R-A Pen 2 direct paths | `goat2_pen2` (GOAT-managed worktree) | lidge (moved from macbookpro2: at its 4-lane cap, 2026-11-30 01:30) | R-D `pen/` import (50c231b) | `mcp:197e65c5-2e19-4ee3-b26e-257fd5659fd9` (lidge, launched 2026-11-30 01:35 KST) |
| R-B relay | `goat2_relay` (GOAT-managed worktree) | lidge (moved from mac-studio: over its 5-lane cap, 2026-11-30 01:30) | R-D `pen/` import (50c231b) + R-0 (4d66879, numbers in PRD part4/relay-measure) | `mcp:59cd6da8-3bda-4e8d-b31f-889ffaec9461` (lidge, launched 2026-11-30 01:35 KST) |
| R-I Home + control record | `goat2_control` (GOAT-managed worktree) | lidge (moved from mac-studio: over its 5-lane cap, 2026-11-30 01:30) | R-D (`pen/` import 50c231b) | `mcp:2da2e0f4-1c73-4e06-9ed5-f37876155e57` (lidge, launched 2026-11-30 01:35 KST) |
| R-H resilience + placement | `goat2_fleet_place` (GOAT-managed worktree) | macbookpro2 | R-I (first merge 92ba030) | `mcp:e97454c1-434b-4315-9410-7c72067a3660` (macbookpro2, launched 2026-11-30 03:05 KST) |
| P3-M mobile browser (not a standalone gate) | `goat2_mobile_browser` (GOAT-managed worktree) | mac-studio | P3-B + P3-U (first merge c555dc7) | `mcp:c1c12f95-ddf5-4b3b-8414-3ab71331763a` (mac-studio, launched 2026-11-30 18:33 KST) |
| P3-D2 / R-G / P5-D parity = lane D | `goat2_parity` | juns-macbook-pro | throughout | lane D thread |

| SQ send-when-idle (Part 1 fix) | `goat2_send_idle` (GOAT-managed worktree) | macbookpro2 | now | `mcp:c1beadb3-bcdc-4b04-9c51-32332ee44358` |


## Machines (2026-11-29)

| Machine | What | Cap |
|---|---|---|
| juns-macbook-pro | home Mac, GOAT 2 (Dev) runs here, reference corpora `~/Developer/codex` | 3 |
| mac-studio | 16c/64GB | 5 |
| macbookpro2 | 15c/48GB | 4 |
| lidge (Linux x86_64, 16c/32GB, 967 GB free) | Rust host/contracts/engines, web typecheck/vitest/playwright; no macOS-only Electron/computer use; `~/Developer/goat2` is a single-branch clone | 4 |
| macmini (macmini-ts, 10c/32GB, ~74 GB free, no node/pnpm) | light lanes only (docs, research, parity specs), no merge gates | 1 |

| E2 host fixes (Linux + gate flakes) | `goat2_host_fixes` (GOAT-managed) | lidge | now | `mcp:ef52683b-cca5-4b69-b010-3d96ff0efd5f` |

| P2-U one provider CLI + updater | `goat2_provider_program` (GOAT-managed) | mac-studio | now | `mcp:2492e7f3-cc75-48fe-a0d9-0bff1efcdd04` |

| R-REF list_refs (contract + host vcs_refs + HostClient) | `goat2_list_refs` (GOAT-managed) | lidge | now | `mcp:e6c12f49-42ea-4a7b-b64f-107f2f130e9a` |


Token-free lane machines (owner 2026-11-30, PART1): pen-linux, pen-cc-01..05, macmini, macbookair; git through the lidge relay (`~/goat2-relay`, systemd user unit goat2-relay-fetch).

Review pool (owner 2026-11-30; lead model Claude Opus 5.5 `anthropic/claude-opus-5-5`, subagents gpt-6.1-terra): pen-cc-01 `mcp:175999c5-1300-4bdf-b827-0f696ff6cd19` (new 09:58; the old `mcp:11525624-...` can no longer replay its history), pen-cc-02 `mcp:5e723f6f-6d24-4ef7-9769-71b6477a8a4a`, pen-cc-03 `mcp:b6e307f0-a1a6-4f6d-87b4-72f71c8cbad7` (SSH aliases lane-cc-0N). Before sending, check `thread.status`: prefer an idle machine. A request sent to a busy pool thread is steered into its running review and can be dropped; if the pool thread has not acknowledged your commit (its last message names your SHA) within 15 min, re-send to another pool machine and say so in the request.

Owner questions (owner 2026-11-30): on Macs with `aside`, queue them with `aside session queue abQKPhrntOQV9jG1 "[<branch> thread <id>] ..."`; on token-free/Linux machines without `aside`, `thread.send` to lane G (juns-macbook-pro, `mcp:c355676a-7fca-48ea-80ed-c6263699fd34`) starting with 'relay to owner'. Do not use GOAT `decision.request`: it lands in that machine's GOAT inbox, which the owner session does not read (P3-S waited 6 h on one).
