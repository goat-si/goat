# GitHub Open PR Triage & GOAT 2 Adoption Map (51 PRs)

> **Status 2027-01-02:** historical record of 2026-12-04. Paths and states below are from that date; open work is in the [backlog](../../backlog/README.md).
>
> **Snapshot**: 2026-12-04 (`goat-si/goat`, 51 open PRs, `#3988`–`#4088`).
> **Key fact**: All 51 open PRs target `base: dev` (GOAT 1); zero open PRs target `goat2`. This document records both the GOAT 1 consolidation disposition and where each PR's design is absorbed into the GOAT 2 P0–P2 PRD.

---

## 1. Triage Summary (51 / 51)

| Category | Count | PRs | GOAT 1 Action | GOAT 2 PRD Absorption |
| --- | ---: | --- | --- | --- |
| **(A-1) Core fixes & features (`mergeable=True`)** | **4** | `#4031`, `#4088`, `#3989`, `#4000` | **Landed on `dev`** via `0356c495278` (batch head `7d44d797115`, auto-closed `#3971`) | **P1** (`P1-01.7`, `P1-03.7`, `P1-04.3`, `P1-02.8`) |
| **(A-2) i18n localization batch (`mergeable=True`)** | **37** | `#3995`, `#3997`, `#4051`, `#4053`–`#4087` | **Landed on `dev`** via `7bb1967d809` (batch head `7d44d797115`, 217 files) | **P2** (`P2-02.4`) |
| **(C) Conflicting / rebase required (`dirty`)** | **6** | `#4026`, `#3991`, `#3992`, `#3993`, `#3994`, `#3998` | **Deferred to `goat2` PRD & closed** (`#4026` conflicted with `#4024`/`#4043`/`#4048`) | **P0** (`#4026` → `P0-02.4`) · **P1** (`#3991`–`#3993` → `P1-04.3`) · **P2** (`#3994`/`#3998` → `P2-02.5`) |
| **(D) Already carried in `#4039` (`e8d97cb2946`)** | **4** | `#3988`, `#3990`, `#4027`, `#4032` | **Closed** citing `#4039` (`e8d97cb2946`) | **P1** (`#4032` → `P1-04.2`) · **P2** (`#3990`/`#4027` → `P2-02.5`) |
| **Total** | **51** | **`#3988`–`#4088`** | **51 → 0 open PRs (`dev @ 7d44d797115`)** | **P0: 1 · P1: 8 · P2: 41** |

---

## 2. Already Landed in `#4039` (`e8d97cb2946`) — Close (4 PRs)

Commit `e8d97cb2946` (`chore: carry reviewed community fixes (#4032, #4027, #3990, #3988) (#4039)`) already carried these four PRs into `dev`:

| PR | Title | Author | Size | GOAT 2 PRD Tracking |
| --- | --- | --- | ---: | --- |
| `#3988` | `docs: align the overview and user guides with current behavior` | `@renningg` | +9/-8 (3f) | Done (GOAT 2 maintains its own docs) |
| `#3990` | `feat(release): include highlights in stable release notes` | `@renningg` | +204/-22 (8f) | **P2 (`P2-02.5`)** — stable release highlights in `goat2-release.yml` |
| `#4027` | `perf(desktop): reuse fonts and device models in macOS updates` | `@renningg` | +16/-15 (3f) | **P2 (`P2-02.5`)** — unpack web fonts & GLB models via `asarUnpack` to shrink macOS update deltas |
| `#4032` | `fix(server): inspect only the worktrees a cleanup sweep reaches` | `@renningg` | +444/-300 (5f) | **P1 (`P1-04.2`)** — lazy git probes & lease re-check in `goat2-host-worktree` |

---

## 3. Core PRs — Adopt & Absorb into GOAT 2 P1 (4 PRs)

| PR | Title | Author | Size | Engineering Summary | GOAT 2 PRD Target |
| --- | --- | --- | ---: | --- | --- |
| **`#4031`** | `fix(server): deliver retried remote workspace results to the parent` | `@renningg` | +403/-103 (25f) | Resolves `#3971`. Adds `preparationAttempt` generation tracking so a retried remote workspace preparation replaces an initial retryable failure on the parent without regressions on older peers. | **P1 (`P1-01.7`)** — `goat2-host-peer`, `goat2-host-core` |
| **`#4088`** | `fix(memory): respect remote store budgets in imports and Fleet` | `@renningg` | +41/-14 (7f) | Direct follow-up to `#4076` (256 MiB budget). Publishes each host's memory budget in `hostStatus` and distinguishes whole-store rejection from the 128 MiB live-content cap across mixed 100 MiB / 256 MiB peers. | **P1 (`P1-03.7`)** — `goat2-host-memory`, `goat2-contracts` |
| **`#3989`** | `fix(web): show the result of manual desktop update checks` | `@renningg` | +254/-57 (5f) | Deduplicates in-flight manual update checks from sidebar/About and shows a single toast with the check outcome. | **P1 (`P1-04.3`)** — `apps/web`, `apps/desktop` |
| **`#4000`** | `feat(voice): local transcript cleanup and model access without a subscription` | `@sanirudh17` | +532/-121 (23f) | Adds deterministic local filler removal, custom vocabulary correction, and optional local/text-provider AI cleanup for Parakeet transcripts without requiring a subscription; requires reviewing `voice:manage` scope boundary. | **P1 (`P1-02.8`)** — `goat2-host-speech` |

---

## 4. Conflicting / Rebase-Required PRs (`dirty`, 6 PRs)

| PR | Title | Author | Size | Status & Rationale | GOAT 2 PRD Target |
| --- | --- | --- | ---: | --- | --- |
| **`#4026`** | `fix(server): restore settled history before thread snapshots` | `@lidge-jun` | +1509/-414 (31f) | Core fix for `#3865` (43.6 GB desktop DB bloat): 7-day settled history archival, pre-snapshot watermark restore, and live subscription before sync completion. Conflicts with `#4014`/`#4018`/`#4024`/`#4048` on `dev`. | **P0 (`P0-02.4`)** — `goat2-thread-store`, `goat2-host-store` |
| **`#3992`** | `fix(desktop): confirm updates when the workspace mounts` | `@renningg` | +256/-89 (13f) | Two-phase `awaiting-workspace` install confirmation so blank-screen boot crashes do not prematurely clear `desktop-update-install.json`. | **P1 (`P1-04.3`)** — `apps/desktop` |
| **`#3993`** | `fix(desktop): offer recovery actions for failed updates` | `@renningg` | +265/-44 (20f) | Surfaces actionable diagnostics (`EACCES`/`EPERM`/`EROFS`), retry, and direct release download links on update failure. | **P1 (`P1-04.3`)** — `apps/desktop`, `apps/web` |
| **`#3991`** | `fix(desktop): open release notes from the update card` | `@renningg` | +166/-31 (5f) | Adds inline "What's changed" release-notes viewer to the sidebar update card. | **P1 (`P1-04.3`)** — `apps/desktop`, `apps/web` |
| **`#3994`** | `feat(desktop): show the transfer rate while downloading an update` | `@renningg` | +148/-30 (11f) | Displays 1-second localized download transfer rate next to update progress. | **P2 (`P2-02.5`)** — `apps/desktop`, `apps/web` |
| **`#3998`** | `refactor(web): group related thread context menu actions` | `@renningg` | +71/-13 (4f) | Groups 16 flat context-menu entries into GOAT Bot and Project submenus with destructive actions isolated at the bottom. | **P2 (`P2-02.5`)** — `apps/web` |

---

## 5. i18n Localization Batch (37 PRs, `@renningg`, Absorbed into `P2-02.4`)

All 37 localization PRs modify shared translation catalogs across web (24), desktop (1), and mobile (12). They consolidate cleanly into a single GOAT 1 `dev` batch and map to GOAT 2 `P2-02.4` so the lifted GOAT 2 UI stays in sync with the shared translation namespace.

### Web i18n (24 PRs)
`#3995` (notes, local connections, shortcut conditions), `#3997` (thread menus & delete confirmations), `#4051` (desktop CLI command setting), `#4053` (sidebar & toolbar labels), `#4054` (decisions workspace & approvals), `#4055` (slow request notices), `#4065` (usage filters & model breakdowns), `#4067` (Bot replies, retries, custom answers), `#4068` (thread attribution & handoff states), `#4069` (provider error titles), `#4070` (startup recovery & error reports), `#4071` (process history columns), `#4072` (unsupported attachment previews), `#4073` (project content search feedback), `#4074` (setup wizard pairing), `#4075` (review diff controls & comments), `#4077` (add provider wizard), `#4078` (GOAT Bot work triggers), `#4079` (guest link notices), `#4080` (pull request filters), `#4081` (provider host sync & ACP session management), `#4082` (custom model price editor), `#4083` (capture shortcut setup), `#4084` (cloud machine & remote launch settings).

### Desktop i18n (1 PR)
`#4066` (native menus & startup recovery).

### Mobile i18n (12 PRs)
`#4056` (decision inbox & approvals), `#4057` (usage limit recovery), `#4058` (connection diagnostics & environment actions), `#4059` (file preview loading states), `#4060` (memory search field), `#4061` (disabled review guide notices), `#4062` (bot task retry action), `#4063` (native navigation accessibility labels), `#4064` (iOS microphone permission prompt), `#4085` (hub devices & Child setup status), `#4086` (voice transcription & model settings), `#4087` (project creation & repository cloning).
