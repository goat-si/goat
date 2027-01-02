# 3-Way Catchup Audit (`t3code` ↔ GOAT 1 ↔ GOAT 2)

> **Status 2027-01-02:** historical record of 2026-12-04. Paths and states below are from that date; open work is in the [backlog](../../backlog/README.md).
>
> **As of**: 2026-12-04 · **Scope**: Commit-level source audit of `pingdotgg/t3code` (MIT) and `goat-si/goat` (`dev` = GOAT 1, `goat2` = GOAT 2).
> **Related**: [`README.md`](./README.md) · [`pr-triage.md`](./pr-triage.md) · [`P0.md`](./P0.md) · [`issue-ledger.md`](./issue-ledger.md)

---

## 1. 3-Way Commit Marker Lineage

GOAT 1 (`goat-si/goat` `dev`) tracks upstream `pingdotgg/t3code` (`main`) through curated cherry-pick chase cycles (`devlog/_chase/10_t3_chase_MOC.md`). GOAT 2 (`goat-si/goat` `goat2`) uses GOAT 1 `916b5ccc1b2` (`v0.1.16`, 2026-11-28) as its primary v1 lift baseline while rebuilding the host in Rust (`crates/goat2-host*`) and lifting the web, desktop, and mobile surfaces.

```mermaid
flowchart LR
  T1["t3code 16858030aab<br/>2026-11-27 #44314"] -->|"GOAT 1 chase #4006-#4009"| G1A["GOAT 1 dev 916b5ccc1b2<br/>v0.1.16 (2026-11-28)"]
  G1A -->|"v1 lift baseline"| G2A["GOAT 2 goat2<br/>initial v1 lift"]
  T1 -->|"+1,188 commits"| T2["t3code ed721f7fb86<br/>2026-12-01 #46703"]
  G1A -->|"+15 commits"| G1L["GOAT 1 7514fe58d14<br/>v0.1.17 + #4033"]
  T2 -->|"GOAT 1 chase #4035, #4037"| G1R["GOAT 1 dev 064e2b2814d<br/>#4076 (2026-12-03)"]
  G1L -->|"+18 commits"| G1R
  T2 -->|"+696 commits (8 feat, 12 perf, 656 fix)"| T3["t3code main e1a0323a45<br/>#48337 (2026-12-03)"]
  G1R -->|"+4 consolidated commits (PRs + chase)"| G1F["GOAT 1 dev 7d44d797115<br/>2026-12-04 sweep (51->0 PRs)"]
  G1F -->|"2026-12-04 catchup PRD"| G2R["GOAT 2 goat2 7005c981109<br/>48 crates / PART_HOT W1c + W5/M5"]
  T3 -->|"MCP audit + PRD ingestion"| G2R
```

### Verified Commit Markers

| Role | Repository / Branch | Commit SHA | Date / Ref | Notes |
| --- | --- | --- | --- | --- |
| **T3 baseline at v1 lift** | `pingdotgg/t3code` `main` | `16858030aab2d7d2df8c6bcc3031df68a96f76a5` | 2026-11-27 (`#44314`) | Chased into GOAT 1 `916b5ccc1b2` (`#4006`–`#4009`) |
| **T3 pre-sweep GOAT 1 marker** | `pingdotgg/t3code` `main` | `ed721f7fb86ed90334d40eed379aa8a541619bf7` | 2026-12-01 (`#46703`) | Chased into GOAT 1 `064e2b2814d` via `#4035` (client) and `#4037` (server/providers/shared/contracts) |
| **T3 partial MCP audit pin** | `pingdotgg/t3code` `main` | `efbd62a7a700a29ad545f8334b2139407875dab3` | 2026-12-03 (`#48313`) | Audited in `docs/lanes/MCP-T3.md` |
| **T3 PRD watermark** | `pingdotgg/t3code` `main` | `e1a0323a4514557829704a5ce0c085a7a1eb9f02` | 2026-12-03 (`#48337`) | **PRD-ingested upstream watermark** (+696 commits after `ed721f7fb86`) |
| **GOAT 1 v1 lift baseline** | `goat-si/goat` `dev` | `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4` | 2026-11-28 (`v0.1.16`) | Primary v1 lift pin in `docs/v1-lift-inventory.md` and `docs/backlog/*.md` |
| **GOAT 1 pre-sweep tip** | `goat-si/goat` `dev` | `064e2b2814d05951c0493410f04582e56ea94243` | 2026-12-03 (`#4076`) | +33 commits after `916b5ccc1b2` prior to the 2026-12-04 consolidation sweep |
| **GOAT 1 PRD watermark (post-sweep)** | `goat-si/goat` `dev` | `7d44d797115498425d98c092f21c8e364586afa6` | 2026-12-04 | **PRD-ingested GOAT 1 watermark**: 4 consolidated commits (`0356c495278` core 4 PRs, `7bb1967d809` 37 i18n PRs, `80062494d1e` selective `t3code@e1a0323a45` chase, `7d44d797115` CI checks); 51 → 0 open PRs |
| **GOAT 2 audited tip** | `goat-si/goat` `goat2` | `7005c981109b167da5219ff63e13f2734ea2f383` | 2026-12-04 | `PART_HOT` Wave 1c + Wave 2 W2-0 shells + `MCP-T3.md` + W5/M5 + CI shard & signing preflight |

---

## 2. Upstream `t3code` Delta (`ed721f7fb86..e1a0323a45`, 696 Commits)

Commit breakdown: **`feat` 8 · `perf` 12 · `fix` 656 · `test` 12 · `chore` 8**.
Scope distribution: `web` 320 · `server` 149 · `shared` 59 · `mobile` 44 · `client-runtime` 27 · `contracts` 11 · `desktop` 8 · `cli` 6 · `acp` 5 · `i18n` 4 · other 63.

| Type | Upstream Commit (PR) | Summary | GOAT 1 Chase Disposition | GOAT 2 PRD Target |
| --- | --- | --- | --- | --- |
| **feat** | `08acacd321` (`#47914`) | Switch iOS mobile terminal to official `libghostty-vt` matching web and Android | Curated adopt (native iOS build) | **P1 (`P1-04.4`)** |
| **feat** | `cb1ea9a213` (`#47234`) | Move threads between projects and recover missing workspace folders | Curated adopt (core recovery) | **P1 (`P1-04.4`)** |
| **feat** | `cd9cda589b` (`#45251`) | Add arrow and text annotation tools to image attachments | Optional adopt | **P2 (`P2-01.12`)** |
| **feat** | `2f3b4e0d6b` (`#44977`) | Quote selected text from Proposed Plans in follow-up replies | Optional adopt | **P2 (`P2-01.12`)** |
| **feat** | `d089b47919` (`#44864`) | Reference another project as a folder (`@`) in the composer | Optional adopt | **P2 (`P2-01.12`)** |
| **feat** | `b0ba1b7963` (`#44840`) | Additional external desktop editor open targets | Low priority | **P3 (`P3-02.5`)** |
| **feat** | `43328e8f0a` (`#47725`) | Granular failure reasons for PR tool call opt-in telemetry | Optional (strictly opt-in) | **P2 (`P2-01.12`)** |
| **feat** | `26e8ab6fa9` (`#44630`) | Upstream `t3.codes/docs` Blume docs deployment | Skip (upstream-only infra) | N/A |
| **perf (12)** | `88df74df7a` (`#48256`), `e1b810e48f` (`#48089`), `59d84c03d6` (`#48231`), `dc11614464` (`#48084`), `496df4028a` (`#47404`), `7d4b3c502b` (`#47780`), `5440750743` (`#47734`), `ab091dfedd` (`#47544`), `02fe7262e0` (`#47115`), `e4b3586f72` (`#46901`), `181bd02092` (`#46905`), `0491050317` (`#46827`) | Skip scheduled-turn history scans, skip decoding completed runs, skip unchanged repo snapshots, cache search snippets / SQLite indexes / PR chains | Priority adopt | **P1 (`P1-03.7`)** (Rust `goat2-thread-store` / `goat2-host-search` / `goat2-host-forge` invariants) |
| **Key `fix` (from 656)** | `efbd62a7a7` (`#48313` fork PR discovery), `3c7d5356aa` (`#48334` ACP form bounds), `4ec5222ffd` (`#48333` ACP long cursor pagination), `85b38005d9` (`#48335` ACP cancelled update lock cleanup), `27c6c1ef33` (`#48425` ACP empty mode), `e1a0323a45` (`#48337` ACP draft title reset), `32a917c921` (`#48277` Android boot/stream wait), `da240fa590` (`#48295` renderer crash URL preservation), `9d6d77edb5` (`#46395` strip unused WASM/musl from server archive), `7c34669e94` (`#47252` Android background kill share retention), `ee25688e26` (`#48148` diff comment Escape), `ed60abf9a4` (`#48141` autosave failure notice), `02fab0a687` (`#48171` fish PATH backslashes), `35d3784d19` (`#28829` org skills) | Server, ACP, mobile, web, release, unicode, and accessibility stability fixes | Selective cherry-pick in consolidated batches | Ingested as invariants in **P1/P2** |

---

## 3. GOAT 1 Post-Lift Delta (`916b5ccc1b2..064e2b2814d`, 33 Commits)

Between GOAT 2's v1 lift pin (`916b5ccc1b2`) and the pre-sweep `origin/dev` tip (`064e2b2814d`), 33 commits landed on GOAT 1:

| GOAT 1 Commit (PR) | Summary | GOAT 2 Status | PRD Target |
| --- | --- | --- | --- |
| `7514fe58d14` (`#4033`) | Pin `cua-driver` `0.69.0-goat.1` | Landed (`Cargo.toml` `cua-driver-contract` `v0.69.0-goat.1`) | Done |
| `77dec68901f` (`#4038`) | GOAT 2 CUA helper compatibility & i18n catalog parser | Landed (H1 `b7af720e0fc` / H2 `0a3d5095110`) | Done |
| `19b0a54fca5`..`b18b15979fb` (`#4013`–`#4025`) | Settled history archive, archive event watermark, running assistant node preservation, live streaming checkpoint overlay, MCP thread page index, SSH concurrent prepare cap | Partial (`goat2-thread-store` uses append-only JSONL + SQLite; 7-day archive/watermark restore and SSH concurrency cap require parity) | **P0 (`P0-02.4`)** · **P1 (`P1-03.7`)** |
| `502ef3875c5` (`#4028`), `a48bf967b7e` (`#4043`), `9fa8369cf8a` (`#4048`), `9713d147729` (`#4049`), `01df19e57b1` (`#4047`), `aff016ec448` (`#4052`), `ebb889fa871` (`#4050`) | Remove multi-env focus resubscription, mobile bottom 3-turn tail & zero-jump anchoring, Pen socket event batching, iPhone lockstep tab switch, fast Usage/HostStatus, Swift self-capture fix | Partial (GOAT 2 has Go Pen proxy `1f9f633a25a` and mobile UI M4/M5; verify 3-turn tail, Pen event batching, Swift self-capture fix) | **P1 (`P1-04.4`)** |
| `89363f49d3a` (`#4046`) | Remove HubProxy delay via direct mobile Pen 1 transport | Superseded architecturally by GOAT 2 native Pen 2 mesh (`goat2-mesh`, `pen/`) | Verify (**P2**) |
| `8b822f70c41` (`#4044`) | Eliminate post-restart SSH reconnect storm (pre-staging, split lanes, lock-free probes) | Pending (aligns with N19 SSH runtime planting) | **P1 (`P1-03.7`)** |
| `c7b774d89cb` (`#4040`), `2c1443b0fa3` (`#4041`), `6438f7688a9` (`#4045`), `00eeb71ef72` (`#4036`) | Mid-turn ACP git diff patches, large diff compaction, held prompt settlement, Stop escalation, `session/load` replay isolation, MCP exclusivity | Partial (`goat2-engine-acp` approval identity landed; verify held prompt settlement, Stop escalation, `session/load` isolation) | **P1 (`P1-02.6`)** |
| `064e2b2814d` (`#4076`) | Raise memory store budget to 256 MiB and prune terminal outbox under pressure | Partial (pair with PR `#4088` remote budget publication in `goat2-host-memory` / `goat2-host-terminal`) | **P1 (`P1-03.7`)** |
| `9343851e3ed` (`#4035`), `f61f7f93a53` (`#4037`) | Curated T3 Code `16858030aab..ed721f7fb86` (1,188 commits): cross-env handoff (`#44773`–`#44775`), per-thread MCP/skills (`#45175`), user-registered MCP OAuth clients (`#46510`), env-var MCP refs (`#45306`), per-project MCP (`#45362`), machine load warnings (`#44713`–`#44714`), image drawing (`#44657`), indefinite snooze (`#39122`), GitLab CI retry (`#45027`), Forgejo auto-merge (`#38773`) | Mostly unported (GOAT 2 lifted from `916b5ccc1b2`) | **P1 (`P1-02.8`, `P1-03.7`, `P1-04.4`)** · **P2 (`P2-01.12`)** |

---

## 4. GOAT 2 Architecture & `PART_HOT` Crate Decomposition Status

At `origin/goat2` (`7005c981109`, 2026-12-04), the workspace comprises **48 crates** under `crates/` (per `docs/structure/41_host_crates.md`):

| Layer | Count | Crates | `PART_HOT` Status |
| --- | ---: | --- | --- |
| **L0 Core & Engines (existing)** | 16 | `goat2-contracts`, `goat2-thread-store`, `goat2-engine-api`, `goat2-engine-codex`, `goat2-engine-claude`, `goat2-engine-acp`, `goat2-engine-sdk`, `goat2-acp-mcp-bridge`, `goat2-control`, `goat2-fleet`, `goat2-memory`, `goat2-mesh`, `goat2-sandbox`, `goat2-screen-cell`, `goat2-secret-redaction`, (`goat2-parity` L7) | **Real (stable)** |
| **L1 Host Base (Wave 0a/0b)** | 5 | `goat2-host-kit`, `goat2-host-testkit`, `goat2-host-api`, `goat2-host-peer`, `goat2-host-store` | **Real landed** (`1cfc19032f8`..`5b43a4bb28c`) |
| **L2 Feature Crates (Wave 1a/1b/1c)** | 13 | `goat2-host-secrets`, `goat2-host-checkpoint`, `goat2-host-skills`, `goat2-host-channels`, `goat2-host-speech`, `goat2-host-diagnostics`, `goat2-host-screen`, `goat2-host-assets`, `goat2-host-engines`, `goat2-host-worktree`, `goat2-host-memory`, `goat2-host-search`, `goat2-host-gateway` | **Real landed** (`b9f6d8bd22a`..`33063c90ad7`) |
| **L3 Composite Crates (Wave 1c)** | 4 | `goat2-host-cua`, `goat2-host-projects`, `goat2-host-forge`, `goat2-host-terminal` | **Real landed** (`ae18972b82a`..`2db144b54c7`) |
| **Wave 2 Crates (W2-0)** | 9 | `goat2-host-mcp-catalog` (L1), `goat2-host-device` (L2), `goat2-host-service` (L2), `goat2-host-mesh` (L3), `goat2-host-ports` (L4), `goat2-host-core` / `goat2-host-ws` / `goat2-host-mcp` / `goat2-host-cli` (L5) | **W2-0 shells landed (`b584cdc8b90`), extraction in flight** |
| **L6 Facade** | 1 | `goat2-host` (reduced from ~527k LOC to ~270k LOC after Wave 1c; Wave 2 leaves server/pen_service/bins/tests) | **Decomposition in progress** |

> **Placement rule**: New PRD work lands inside the owning `goat2-host-*` crate rather than re-expanding `goat2-host`. Work targeting Wave 2 domains (`core`, `ws`, `mcp`, `device`, `service`, `mesh`) sequences immediately behind the corresponding Wave 2 move to avoid merge conflicts.

---

## 5. 12-Domain Parity Matrix (`t3code` vs GOAT 1 vs GOAT 2)

| # | Domain | `t3code` (`e1a0323a`) | GOAT 1 (`7d44d797`) | GOAT 2 (`7005c981`) | GOAT 2 Maturity | Key Remaining Gaps (PRD Targets) |
| --- | --- | --- | --- | --- | ---: | --- |
| 1 | **Orchestration & Thread Store** | Effect-TS + `statev2.sqlite` (127 migrations) | Effect-TS + `statev2.sqlite` + archive watermark | Rust `goat2-thread-store` (append-only JSONL + SQLite) + `goat2-host-store` | **80%** | Running-state UI fold, invalid `mode` thread lock, 7-day archive / 43 GB compaction (`#3865`/`#4026`), orphan `preparing` watchdog (`#3595`) → **P0** |
| 2 | **Provider Engines · ACP · Fork/Compaction** | 10 built-in drivers + ACP registry + Portable Fork | Multi-provider + ACP diff/held-prompt hardening | `goat2-engine-{codex,claude,acp,sdk}` + `goat2-host-engines` | **75%** | Silent retry stall, late queued turn after Stop (`#3444`), Portable Fork fallback (`#3348`), compaction tool-name validation (`#2826`), empty `enum` schema (`#3773`), ACP background wake (`#3822`) → **P0/P1** |
| 3 | **MCP Agent Control Plane (`/mcp`)** | 17 toolkits, 99 tools, OAuth 2.1, per-thread MCP | 2-tool (`goat_describe`/`goat_call`), 150+ paths, remote describe/status/wait, receipts | 2-tool design + `MCP-T3.md` audit landed | **65%** | Cross-thread local read (S1) & send (S2) (**P0**), remote `status`/`wait` & `describe`, `pending_request.*`, keyed receipts, per-thread MCP & OAuth clients (`#45175`/`#46510`) → **P0/P1/P2** |
| 4 | **Delegation · GOAT Bot · Channels** | Durable workflows + scheduled tasks | GOAT Bot Home + Slack/iMessage + remote delegation | `goat2-host-channels` + Bot Home/Chat + scheduled tasks | **70%** | Remote thread delete/archive/stop (**P0**), `thread.report_result` (`#3178`), restart completion delivery (`#3392`), workspace retry generation (`#3971`/`#4031`), denied-host cache hiding (`#3472`/`#3473`) → **P0/P1** |
| 5 | **Memory Pipeline** | FTS5 message search | Dedicated memory store (256 MiB) + auto-summary/import | `goat2-memory` + `goat2-host-memory` (W1c complete) | **78%** | Memory pause fencing at all provider send boundaries (`#3973` **P0**), remote budget publication (`#4088` **P1**), CI ONNX static-link fix (**P0**) |
| 6 | **Git Worktrees · Checkpoints · Forge (PR)** | APFS CoW worktrees + hidden-ref checkpoints + GitHub/GitLab/Forgejo/Bitbucket/AzDO | Same + lazy cleanup probe (`#4032`) | `goat2-host-worktree`, `goat2-host-checkpoint`, `goat2-host-forge`, web Pulls screen (W3) | **76%** | Cleanup snapshot-to-delete race (`#3758` **P0**), cross-server revert lock (`#3703` **P0**), remote managed worktrees, restored-worktree PTY path (`#3690`), PR write RPCs / GitLab paging → **P0/P1/P2** |
| 7 | **Computer Use · Live Preview · Devices** | Playwright/Electron preview + iOS/Android simulators | `cua-driver 0.69.0-goat.1` + macOS/Win helpers + preview relay | `goat2-host-cua`, `goat2-host-screen`, `goat2-host-device` (macOS Dev wired) | **72%** | macOS TCC inheritance isolation (`#1208`), Stop/private focus-probe race (`#1303`), `selectText` browser guard (`#3935`), Nightly/Prod signing, Windows restart auth (`#4034`), N18 daemon project auth → **P0/P1** |
| 8 | **Mesh (Pen) · SSH · Remote Auth** | T3 Connect + LAN/Tailscale/SSH + DPoP | Pen 1 + HubProxy + SSH + Tailscale | Native Pen 2 mesh (`goat2-mesh`, `pen/`) + `goat2-host-peer` + `goat2-host-mesh` | **75%** | Hybrid X25519+ML-KEM & Ed25519+ML-DSA-65 (**P0**), capability URL session revocation (`#3596` **P0**), `SshPairingError` redaction (`#3262` **P0**), fenced Child sync (`#3004`), SSH reconnect storm (`#4044`), N19 SSH planting → **P0/P1/P2** |
| 9 | **Desktop Web UI & Electron Shell** | React 19 + TanStack Router + TipTap v3 + Ghostty | Lifted base + GOAT Bot / Fleet / Pulls / CUA | Lifted UI W1–W5 (`V1PullRequestsScreen`, Fleet provider nodes, inline chips) | **79%** | Markdown `data-alert` prototype crash (`#3302` **P0**), Details/sidebar globe & worktree markers, updater UX (`#3989`/`#3991`–`#3994`), Bot Home 980px & draft persistence (`#3367`/`#3474`), 37 i18n PRs → **P0/P1/P2** |
| 10 | **Mobile App (iOS / Android)** | Expo/RN + `libghostty-vt` (incl. iOS `#47914`) | RN + direct Pen 1 + bottom 3-turn tail | RN + M4 composer/capsule/remote fold + M5 shared tab header | **74%** | Queued messages shown as sent (**P0**), iOS DB migration recovery (`#3585` **P0**), Priority row words/colors, remote Mark all as read, native Pen proxy build, iOS `libghostty-vt` (`#47914`), Android font scaling (`#3693`) → **P0/P1/P2** |
| 11 | **Speech · Terminal · Assets** | Apple Speech + Parakeet + `libghostty-vt` + previews | Parakeet + dictation + terminal | `goat2-host-speech`, `goat2-host-terminal`, `goat2-host-assets` | **74%** | macOS mic permission process separation (`#2008` **P0**), local transcript cleanup without subscription (`#4000` **P1**), mobile HTTP speech scope (**P2**) |
| 12 | **Release · CI · Packaging · Security** | GitHub Releases + signing | `goat-nightly.yml` → `goat-si/goat-releases` | `goat2-release.yml` + dryrun tag (`goat2-dryrun-v0.1.0-nightly.20261204.1`) | **68%** | GitHub CI ONNX static-link & seam test green (**P0**), local Nightly public key bundling (**P1**), Linux `.deb` validation (`#1777` **P0**), Windows WSL popup (`#3806` **P1**), Linux desktop identity (`#1778`), `libatomic` (`#2337`) → **P0/P1/P2/P3** |

**Overall GOAT 2 catchup maturity**: **~74%** across the 12 domains. Core Rust host decomposition (Wave 1c) and primary UI surfaces (W1–W5, M4–M5) are landed; closing the 19 P0 issues, Wave 2 crate moves, public Nightly CI, and curated `t3code` / GOAT 1 feature deltas completes the path to GA.
