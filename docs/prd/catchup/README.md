# GOAT 2 Catchup PRD (P0–P3)

> **Status 2027-01-02:** historical record of 2026-12-04. Paths and states below are from that date; open work is in the [backlog](../../backlog/README.md).

This directory captures the full commit-based catchup audit across upstream `pingdotgg/t3code` (MIT), GOAT 1 (`goat-si/goat` `dev`), and GOAT 2 (`goat-si/goat` `goat2`), together with the 100% triage of open GOAT 1 pull requests (51 PRs) and the complete ingestion of all 99 open `goat-si/goat` GitHub issues into prioritized P0–P3 GOAT 2 requirements.

All requirements follow the severity discipline in [`docs/backlog/README.md`](../../backlog/README.md) and respect the `PART_HOT` Rust crate decomposition in [`docs/structure/41_host_crates.md`](../../structure/41_host_crates.md).

---

## Commit Marker Watermarks ("PRD Ingested Up To")

Future incremental catchup sweeps only need to inspect commits strictly after the watermarks below (`git log <watermark>..HEAD`).

### Pre-Sweep Baseline Markers

| Repository / Branch | Baseline Commit SHA | Date / Tag | Significance |
| --- | --- | --- | --- |
| **GOAT 1 v1 lift baseline (`goat-si/goat` `dev`)** | `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4` | 2026-11-28 (`v0.1.16`) | Primary reference pin used by `docs/v1-lift-inventory.md`, `docs/PROVENANCE.md`, `docs/parity/*`, and `docs/backlog/P0..P3.md` |
| **`t3code` pin at v1 lift (`pingdotgg/t3code` `main`)** | `16858030aab2d7d2df8c6bcc3031df68a96f76a5` | 2026-11-27 (`#44314`) | Upstream commit chased by GOAT 1 `916b5ccc1b2` (`#4006`–`#4009`) |
| **`t3code` pin chased by GOAT 1 `064e2b2814d`** | `ed721f7fb86ed90334d40eed379aa8a541619bf7` | 2026-12-01 (`#46703`) | Upstream commit chased by GOAT 1 `#4035` / `#4037` prior to the 2026-12-04 sweep |
| **GOAT 2 partial MCP audit pin (`docs/lanes/MCP-T3.md`)** | `efbd62a7a700a29ad545f8334b2139407875dab3` | 2026-12-03 (`#48313`) | Upstream pin audited for the `/mcp` control plane in `docs/lanes/MCP-T3.md` |

### PRD Ingested Up To (Watermark Snapshot — 2026-12-04)

```yaml
prd_watermark_as_of: "2026-12-04"
t3code_ingested_sha: "e1a0323a4514557829704a5ce0c085a7a1eb9f02"   # pingdotgg/t3code main (#48337)
goat1_pre_release_sha: "064e2b2814d05951c0493410f04582e56ea94243" # goat-si/goat dev (#4076, pre-sweep)
goat1_ingested_sha: "7d44d797115498425d98c092f21c8e364586afa6"    # goat-si/goat dev (2026-12-04 consolidated PRs + t3code chase)
goat2_audited_sha: "7005c981109b167da5219ff63e13f2734ea2f383"     # goat-si/goat goat2 (base tip for this PRD sync)
github_open_issues_ingested: 99                                   # goat-si/goat issues through #4034 (100% mapped P0-P3; #3971 closed via 0356c495278)
github_open_prs_triaged: 51                                       # goat-si/goat PRs through #4088 (51 -> 0 open on dev)
```

---

## Document Map

| Document | Scope | Coverage |
| --- | --- | --- |
| [`README.md`](./README.md) | Index & Commit Marker Watermarks | Pre-sweep baselines, PRD-ingested watermarks, severity totals |
| [`catchup-audit.md`](./catchup-audit.md) | 3-Way Catchup Audit (`t3code` ↔ GOAT 1 ↔ GOAT 2) | Commit lineage, 696-commit upstream delta, 33-commit GOAT 1 post-lift delta, `PART_HOT` 48-crate status, 12-domain parity matrix (~74%) |
| [`pr-triage.md`](./pr-triage.md) | Open PR Triage & Adoption Tracking | All 51 open `base: dev` PRs classified with GOAT 1 adoption and GOAT 2 P0–P2 PRD targets |
| [`P0.md`](./P0.md) | **P0 — Critical / Blocking** | 19 issues + PR `#4026` + existing GOAT 2 P0 backlog + MCP S1/S2 + `PART_HOT`/CI/crypto gates |
| [`P1.md`](./P1.md) | **P1 — Core / High** | 34 issues + PRs `#4031`/`#4088`/`#4000`/`#3989`/`#3991`–`#3993`/`#4032` + existing GOAT 2 P1 backlog + core T3/GOAT 1 deltas |
| [`P2.md`](./P2.md) | **P2 — Enhancement / Medium** | 32 issues + PRs `#3998`/`#3994`/`#3990`/`#4027` + 37 i18n PRs + existing GOAT 2 P2 backlog + MCP S3–S5/P2 |
| [`P3.md`](./P3.md) | **P3 — Backlog / Low / Research** | 14 issues (CI/flaky tests/build tooling/deferred upstream chase) + existing GOAT 2 P3–P5 backlog + MCP P3 |
| [`issue-ledger.md`](./issue-ledger.md) | **100% Issue Coverage Ledger (99 / 99)** | Exact 1:1 mapping from every retired `goat-si/goat` issue (`#275`–`#4034`) to its PRD grade, ID, and file |

---

## Priority Distribution Summary

| Grade | Severity Definition (`docs/backlog/README.md`) | Ingested Issues | Ingested PR Designs | Key Upstream / GOAT 1 Deltas |
| --- | --- | ---: | --- | --- |
| **P0** | Data loss, security/secret boundary defect, release/merge blocker, or thread run/stop/delete state misstatement | **19** | `#4026` (7-day settled archive & snapshot restore) | GOAT 1 `#4013`–`#4024` archive watermark, `#3915`/`#3919` opt-in telemetry invariant, MCP S1/S2 |
| **P1** | Primary user flow, delegation/bot/mesh/provider stability, or daily-visible UI bug | **34** | `#4031`, `#4088`, `#4000`, `#3989`, `#3991`–`#3993`, `#4032` | GOAT 1 `#4043`–`#4052`/`#4076` perf & 256 MiB budget, T3 `#47914` iOS `libghostty-vt`, `#47234` thread move, `#44773`–`#44775` handoff, `#45175`/`#45306`/`#46510` MCP |
| **P2** | Domain parity gap, secondary bug, accessibility, i18n, Linux/service hardening | **32** | `#3998`, `#3994`, `#3990`, `#4027`, 37 i18n PRs | T3 `#45251` image annotations, `#44977` plan quotes, `#44864` project folder `@` refs, `#45027`/`#38773` GitLab/Forgejo CI |
| **P3** | CI/flaky test reliability, build tooling, deferred upstream chase selection, long-term proposals | **14** | — (4 superseded PRs `#3988`/`#3990`/`#4027`/`#4032` already in `#4039`) | Deferred chase `#2343`/`#2832`/`#3176` (`cb931fcbe2` candidate for early promotion), MCP long-tail 100+ verbs |
| **Total** | **100% Zero-Drop Ingestion** | **99 (100%)** | **51 (100% triaged; 0 open)** | **`t3code @ e1a0323a45` · `goat1 @ 7d44d797115` · `goat2 @ 7005c981109`** |
