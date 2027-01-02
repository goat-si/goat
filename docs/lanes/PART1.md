# GOAT 2 Part 1 lanes (Rust host)

Design source of truth (read first): PRD `part1`
(source `prd-src/part1/*.md` in the design PRD).
Pages: `index`, `perf` (GOAT v1 bottlenecks), `cases` (ADE survey), `model`, `storage`, `runtime`,
`mcp`, `plan` (decisions, "host is Rust", "GOAT v1 equal-behaviour port", lane table).

## Lift from GOAT v1 first (owner rule, 2026-11-28, applies to every lane)
- **Anything that can be carried over from GOAT v1 must be carried over.** Before writing a component, type,
  algorithm, UI piece, copy string, icon, token or test, look for it in v1 (`~/Developer/goat`, `origin/dev`)
  and lift it: same structure, same values, same names where they still fit. New code only where v1 has nothing
  usable or where a written GOAT 2 decision says to differ.
- **Always read the actual v1 source code** (`git show origin/dev:<path>`, `git grep`), never a screenshot, a
  running app, memory or a description of it. UI work resolves v1's Tailwind classes against v1
  `apps/web/src/index.css` tokens; Rust ports keep v1's semantics with file:line refs.
- Every lift is recorded in `docs/PROVENANCE.md` (GOAT 2 path, v1 path at `origin/dev` commit, verbatim /
  adapted / ported-to-Rust). PR/merge notes list what was lifted vs written new and why.
- Paper boards follow the same rule: screens are drawn from v1 component code (structure, sizes, colors,
  copy), not re-imagined.

- **Pin exception (owner 2026-11-29 ~22:20 KST, PRD perf.md #14):** these v1 files are lifted from `502ef3875c5`
  (v1 PR #4028, the multi-machine focus-freeze fix) or later, never from `916b5ccc1b2`: `wakeups.ts`,
  `desktopWakeups.ts`, `platform.ts`, `shell.ts`, `threadFamilies.ts`, `remoteLauncherFamilies.ts`,
  `RemoteLauncherReads.tsx`, `threadShell.ts`. PROVENANCE rows for them name the commit. The gap audit flags any
  copy that matches the 916b5cc version.

## docs/structure/ (code-structure SSOT)
- `docs/structure/` on `goat2` is the single source of truth for where code lives and how parts talk
  (map, processes, data, wire, deps, gaps). Read it before adding a crate, module, frame or dependency.
- Code must match it. Do not edit it yourself: propose changes with
  `aside session queue <owner> "[goat2_<lane> thread <id>] structure: <file> - <what/why>"`; the owner updates it.

## Design PRD
- PRD source: the design PRD (pages in `prd-src/`, Part 1 in
  `prd-src/part1/*.md`, decisions in `prd-src/decisions.md`, roadmap in `prd-src/roadmap.md`).
- When your work shows the PRD is wrong, missing or out of date, **ask the design owner first**
  (`aside session queue abQKPhrntOQV9jG1 "[goat2_<lane> thread <id>] PRD update: <page> - <what and why>"`).
  Only after an OK: edit just those lines, `npm run build` must pass, commit only your files
  (`git add <files>`, never `npm run ship` / `git add -A`, other agents edit the same repo),
  `git pull --rebase origin main`, `git push origin HEAD:main`, then send the commit hash back.

## Fixed decisions (do not reopen; ask if you think one is wrong)
- Host is Rust, UI stays TypeScript/React. Data dir `~/.goat2`.
- Per-thread folder `threads/<id>/{goat.jsonl, card.json, blobs/}`; `goat.jsonl` is the only source,
  card index (`cards.sqlite`) is a rebuildable cache. No "read every thread body" API. No migrations
  of the log (per-line `v`). Cursor `(epoch, seq)`. Append-only text streaming `{itemId, offset, text}`.
- Copy user messages and final assistant text; no deltas stored. Tools: name/summary/engine locator, PLUS the tool's
  final output (CommandExecution / DynamicTool), redacted with goat2-secret-redaction and capped at 256 KiB, written to
  `blobs/<itemId>-<rand>.txt` through `ItemCompleted.blob` (owner 2026-12-01: engines other than Codex cannot re-read
  output, and Codex only while its session lives; 262/262 old items showed "Output isn't available any more"). Readers
  (`get_turn_item`) use the blob first, the engine's `read_item` only as a fallback. GOAT 1 also kept tool output.
- Follow-ups: human/worker threads `steer`, bot threads `followup`, `interrupt` only by explicit button.
  As in v1: a steer refused at admission fails closed. An ordinary start onto a Codex turn GOAT never owned is sent
  into that turn as a steer and the run adopts it (v1 `CodexTurnStartGuard.ts:139-213`); if Codex refuses that
  steer the start waits for the turn to end (owner 2026-12-04, goat2_codex_orphan_turn; v1 failed there), and a
  thread busy with no turn Codex can name still fails closed. A steer the engine declines after admission becomes a
  queued followup with the same message id, child-result wakes too (`EffectWorker.ts:310-360`). No
  interrupt demotion: Stop holds the queue, stops wait-mode children, async children keep running and
  report later as inputs (`ChildNeedsStop.ts:5-50`). Owner decision 2026-11-28, see docs/parity/.
- Caps: no fixed run cap (the host admits runs by its own load, owner 2026-11-29; `GOAT2_MAX_RUNS` sets one),
  2 concurrent starts, 32 busy children per parent thread, and a worker cannot have children (depth 1).
- One Codex app-server process per thread; an idle one stops after at most 10 min, sooner when it can resume. Agent commands under `nice -n 10`.
- Stopping this machine's GOAT server ends the work on this machine only (owner 2026-11-29; was worded "quitting the
  app ends the work"); on its next start running runs become `interrupted` / `unknown` (`unknown` is never
  auto-resent). Work on another machine never stops because this app or server quit, slept or disconnected. One
  server per machine: never start a second server next to a running one (docs/DECISIONS.md 2026-11-29). Cloud execution is a separate later design.
- GOAT v1 (`goat-si/goat` dev, `~/Developer/goat`) is the behaviour reference. Port with **equal
  behaviour**: v1 capability flags (`packages/contracts/src/providerCapabilityParts.ts`) and
  thread/queue/child semantics (`thread.send/wait/watch/report_result`, `queue.*`, child wakes).
  Lift once, do not chase v1 or upstream.

## Workspace
- Rust workspace at repo root `Cargo.toml`; crates under `crates/goat2-*`. Only touch your lane's
  crate(s) plus files the lane table lists. Shared types go through `goat2-contracts` (lane C).
- Branch and worktree: `goat2_<lane>`, based on `goat2`, in the worktree GOAT creates for the lane (`AGENTS.md` section 2).
- One shared Rust build cache: **kache** (global `rustc-wrapper = "kache"` in `~/.cargo/config.toml`). Never override
  `RUSTC_WRAPPER`, never re-enable `CARGO_INCREMENTAL`. A host without it: `scripts/dev-machine-check.sh` says what is
  missing and the owner installs it (`AGENTS.md` sections 7 and 9). Report `kache stats` hit rate in PRs.
- Toolchain 1.95 (`rust-toolchain.toml`). `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` (tests are linted too), `cargo test -p <crate>`.
- **Disk (owner rule 2026-11-29): follow `AGENTS.md` "Worktrees, disk and caches"** at the repo root. Short form:
  no `.dSYM` (dev/test `debug = false`: kache bundles any debug info into .dSYM; one-off `CARGO_PROFILE_DEV_DEBUG=line-tables-only` then `cargo clean -p <crate>`); builds only in the fixed folders (merge `~/Developer/goat2`, your lane worktree,
  one reused review worktree `~/Developer/goat2_review` per machine, `~/.cache/goat2/devbuild`, scratch under
  `~/.cache/goat2/scratch/<lane>/`), never a `/tmp` clone or a fresh `CARGO_TARGET_DIR`; run
  `scripts/disk-preflight.sh` before heavy commands (refuses below 40 GB free: stop and ask the owner); when the
  lane ends, `scripts/sweep-lane.sh <its worktree> --yes` removes its worktree and target.

## How to work
- Run under the **cxc-loop** skill (`$cxc-loop`), required: `cxc loop init --objective ... --session <threadId>
  --criterion ...` (criteria = your lane's done criteria), phases via `cxc orchestrate <phase>` (PABCD gates),
  tasks via `cxc loop add-work-phase` / `add-task` / `complete-task`, `meet-criterion` with evidence,
  owner questions via `cxc loop ask` plus `aside session queue`.
- Use subagents on `gpt-6.1-terra` (Codex instance) freely for parallel implementation, tests and
  review. Heavy builds/tests may go to other GOAT hosts with `goat_task_create`
  (`target.host`: `linux` 32 cores, `mac-studio`, `lidge`, `desktop-c795oh4` for Windows), which
  clone/fetch `goat-si/goat` branch `goat2_<lane>` themselves.
- **Windows-touching changes run `fp preflight` first** (owner 2026-12-07): before changing how GOAT spawns a process, reads PATH/PATHEXT or
  passes text or exit codes across a Windows tool, run `bun $FP_HOME/scripts/fp.mjs preflight --runtime <node|bun|python> --operation
  <spawn|env-path|encoding|redirect|exit-code|quoting|install|ci> [--target <cmd>]` from a clone of github.com/lidge-jun/fuck-powershell and cite
  the cases it ranks in the PR; the case-by-case audit is `docs/design/windows-landmine-audit.md`.
- Research with Aside before design decisions: `zsh -l -c 'aside exec --json "<question>"'`
  (web + browser). Cite the URLs you used in the PR body.
- Ask the design owner (Aside session `abQKPhrntOQV9jG1`) when a decision is unclear or you want to
  change a fixed decision:
  `zsh -l -c 'aside session queue abQKPhrntOQV9jG1 "[goat2_<lane> thread <threadId>] <question>"'`
  Include your GOAT threadId; the answer comes back as a message in your GOAT thread. Keep working on
  other parts while waiting.

## Delivery
- **[Landing speed](../operations/landing-speed.md) is the landing policy** (individual PR, coordinator train, release). It
  replaced the 2026-11-28 to 2026-12-05 procedures of this section: lanes landing themselves, the merge desk and its batch
  trains, `scripts/lane-merge.sh` landings and the manual merge block. Nothing lands through them any more; their text is in
  this file's history (`926123a41db`).
- **Speed rules (owner 2026-11-30) that still apply.** They keep their old numbers because code comments cite them; rules 1
  and 3 are replaced by landing speed.
  - **Rule 2. 3-tier smart verification (owner 2026-12-01, replaces "affected scope").**
     - **Tier 1, local Dev build: test-exempt.** `scripts/build-dev-app.sh` builds, signs, checks the fuses and
       bundle, and installs without running test suites (~2-3 min warm); `--with-tests` restores typecheck,
       `cargo test --workspace --locked` and the macOS FSEvents test.
     - **Tier 2, `$cxc-loop` lane checks: diff-scoped.** No Rust change (nothing under `crates/`, no
       `Cargo.toml`/`Cargo.lock`) runs no cargo: `pnpm -r typecheck` when TS changed, `pnpm check:ratchets`, the
       marker check. A Rust change runs `cargo fmt --check`, `cargo check --workspace --all-targets --locked` and
       clippy + `cargo test -p` for the touched crates only (root manifests alone: the workspace check only).
     - **Tier 3, full suite:** Stage 3 of [landing speed](../operations/landing-speed.md#stage-3-release-or-base-recovery).
  - **Rule 4. Review by risk, at most two rounds (owner rule 2026-11-30, replaces the old round rule).**
     - **Full independent review** only for risky code: thread store / log / fold, secrets and redaction, mesh / Pen /
       control (raft), computer use and screen_run, keyed MCP / idempotency, process/sandbox/permissions, contracts.
     - **Light check** (one quick reviewer pass, or none when the gate + a screenshot/e2e proves it) for UI-only, test-only,
       docs-only, provenance-only and small fix-forward slices.
     - **Max two rounds.** Round 2 happens only if round 1 found a P0/P1. Only P0/P1 block; every P2/P3 merges and is fixed
       forward in the next slice (a P2 never holds a merge). No third round: if round 2 still finds a P0/P1, split off and
       merge what passed, and send the owner the open item.
     - A required review passes on the exact lane head, with each blocking finding fixed or rebutted with evidence. Green
       tests alone are not enough. A conflict fix gets no new review unless it changes behaviour in the thread store/log,
       secrets, mesh/Pen or CUA permissions; then one light check (owner 2026-12-04).
     - **Every review answers "what does GOAT 1 do here that this slice doesn't?"** (cite v1 `file:line` at the pin): missed
       v1 conditions, half-merged features and cross-lane halves are the bugs reviews kept missing (G12, G16).
  - **Rule 5. Host changes are checked on macOS and Linux.** A squash that touches `crates/goat2-host` (or a crate it depends on)
     merged from a Linux machine gets a post-merge `cargo build -p goat2-screen-cell && cargo test -p 'goat2-host*'` on macbookpro2 within the hour (the glob also takes every goat2-host-* crate split out of goat2-host, PART_HOT) (owner 2026-11-30: mac-studio is reserved for lane G's Dev build gate and its own lanes; its load hit 37-40 on 16 cores from parallel post-merge checks and turned timing tests red). Any Mac gate or check waits while the 1-minute load is above the machine's core count, and from a
     Mac a post-merge run on a Linux lane machine; the merging lane owns any OS-only red it finds (fix forward at once).
   - **Where heavy work runs (owner 2026-11-30, revised 23:15: pen-linux is CI-only).** Builds and test runs go to the
     strongest idle machine of the right OS, not to the lane's own machine: Linux full runs
     (`cargo test --workspace`), Linux post-merge checks, load/flake loops and Android builds run on **lidge
     only**. **pen-linux is reserved for CI** (the lidge-ci self-hosted runner pool for goat, opencodex, goat-cu, direction-board, ima2-router): no lanes, gates, post-merge checks or load loops there, so CI keeps its CPU; do not ssh coding work to it. The pen-cc-01..05
     VMs (4 cores, 15 GB each) take reviews, TS/web/desktop unit tests, typecheck and single-crate checks, not
     whole-workspace Rust builds. macOS-only work stays on Macs: the Dev app build on mac-studio, macOS post-merge on
     macbookpro2. Lanes without GitHub credentials (pen-cc VMs) push from a worktree of `~/Developer/goat2` whose
     `origin` is the token-free relay `goat2-relay:goat2-relay/goat.git` on lidge; never add a github.com remote or a key
     there. The 1-minute-load rule applies everywhere.
  - **Rule 6. Split features ship behind a switch.** When one feature lands in pieces across lanes (host half + web half), the
     first piece ships disabled (a host capability or settings flag) until the last piece lands, so a half feature is
     never what the person sees (G12 lost text because the web half landed alone).
  - **Rule 7. Look at it after the Dev build.** Lane G, after each Dev install, opens the changed user-visible surfaces once
     (screenshot) and pings the owning lane on anything wrong; the hourly gap audit stays as the second net.
- **Both OSes before merging (owner rule 2026-11-29 ~21:30 KST):** a lane on Linux (lidge) runs its changed crates'
  tests on a Mac too (`ssh mac-studio`, scratch worktree of its branch under GOAT's managed worktrees), and a lane on a
  Mac that touches OS-facing code (file watching, sockets, processes, paths) runs them on lidge. P3-F's file watcher
  passed on Linux and turned goat2 red on every Mac (FSEvents), blocking all Mac gates and the Dev build.
- **Token-free lane machines (owner 2026-11-30):** `pen-linux` (32 cores, Linux), `pen-cc-01`..`05` (4 cores each,
  Linux), `macmini` and `macbookair` have no GitHub token. Their `~/Developer/goat2`
  `origin` is the git relay on lidge (`goat2-relay:goat2-relay/goat.git`, reached through Pen); the relay's
  pre-receive hook pushes every update to GitHub first and accepts it only if GitHub did (goat2 plain, other refs
  with a lease), so fetch and push work unchanged. Only `goat2*` branches go
  through it. v1 is a blobless clone at `~/Developer/goat`; `~/Developer/codex` is not there (ask the owner).
  `macbookair` cannot link Rust (Command Line Tools older than its SDK): TS-only lanes there. These machines reach
  `juns-macbook-pro-origin`, `mac-studio`, `macbookpro2` and `lidge` by those ssh names (Pen).
- **Model mix (owner 2026-11-30):** lanes on the token-free machines run on Claude Opus 5.5 (replaces Kimi K3.1 Pro, owner 2026-11-30) at effort `max`
  (`kimi/k3.1-pro`) and send implementation, research and review subagents to `gpt-6.1-terra`.
- **Stacked start (owner 2026-11-30):** a lane whose gate lane has not landed may start from the gate's branch head (worktree
  baseRef = the gate branch). Parent updates, retargeting and landing order follow
  [landing speed](../operations/landing-speed.md#stage-1-individual-pr). Lanes on token-free machines: keep planning,
  integration and review decisions on the lead model, send implementation/research/tests/reviews to `gpt-6.1-terra`
  subagents with disjoint file sets; talk to other lanes with goat `thread.send` (hosts `juns-macbook-pro-origin`,
  `mac-studio`, `macbookpro2`, `lidge`); owner questions and `docs/structure/` rows go to lane G (host
  `juns-macbook-pro-origin`, `mcp:c355676a-7fca-48ea-80ed-c6263699fd34`) to relay.
- **Lanes run on several machines (owner rule 2026-11-28 ~23:45 KST):** this Mac was overloaded (load 57 on 18
  cores), so lanes are spread over `mac-studio` and `macbookpro2` (both have `~/Developer/goat2` and
  `~/Developer/goat` with v1 `916b5ccc`). Never `--force`/`--force-with-lease` on `goat2`.
  Heavy commands (cargo test --workspace, pnpm build, Playwright) run on the lane's own machine only.
- **Public repo hygiene** (owner rule 2026-11-29): this `goat2` repo is public — never put third-party/proprietary source analysis here or deploy internal UI prototypes to a public host; keep those in the design PRD.
- **History restarted 2026-11-29**: public `goat2` began again as one clean commit (`3971402`); the old history and
  every old `goat2*` branch are in the private `goat-si/goat2-archive`. Never push a branch containing old-history
  commits to `goat-si/goat` (move work with `~/Developer/goat2-reset/rebase-lane.sh e7a5c79ecf5d6c14f4e7b19b3ad09bfe8dface31`).
- **Stale-lock test (owner 2026-11-29):** a dead PID in a lock's `owner` file proves nothing (agent shells exit after
  every command while the review keeps running). A review lock is stale only if `lsof +D ~/Developer/goat2_review`
  shows no process AND its `owner` file is older than 30 minutes; write `<lane> <thread id> <date +%s>` into it.
- **Never `rmdir`/`rm` a lock you did not create** (a failed `mkdir` means someone else holds it). Builds never run in
  `~/Developer/goat2`; lane G builds in its own detached worktree.
- `goat2` must always build. A contract change that breaks another lane's code is announced to that lane before it lands, and
  the fix lands right after (or in the same PR if small).
- Never touch `dev`. Author `JUN <jun@lidgeai.com>`.

## Lanes
Status 2027-01-02: a record of the first Part 1 lanes. Every crate and app in the table exists.

| Lane | Branch / folder | Crates | Done when |
|---|---|---|---|
| C contracts | `goat2_contracts` | `goat2-contracts` | ThreadCard, the 12 log events, TurnItem subset (from v1 `orchestrationV2.ts`), capability flags (from v1 `providerCapabilityParts.ts`), subscribe frames; `ts-rs` TS output + JSON Schema generated into `packages/contracts-rs/`; round-trip tests. **Ship a first cut early** (types only) so A/B can depend on it. |
| A thread_store | `goat2_thread_store` | `goat2-thread-store` | Append, card fold with `appliedSeq`, atomic card.json, cards.sqlite rebuild from folders, `read(after)` / `readPage(before, limit)` / reset reasons, blobs >64 KB, startup with 1,000 threads measured and reported. |
| B engine_codex | `goat2_engine_codex` | `goat2-engine-codex` | Driver on `codex-app-server-protocol`: thread start/resume, turn start/steer/interrupt, item/completed -> log events, approvals, GOAT MCP injection, process group + nice; fake codex replaying recorded sessions; capability flags equal to v1 `CodexCapabilities.ts`. |
| D parity | `goat2_parity` | `goat2-parity`, `docs/parity/` | Written v1 behaviour spec (follow-up modes, steer refusal, child wake, restart settlement, thread.send/wait/watch/report_result, queue edit/promote) with v1 file:line refs; recorded Codex scenarios runnable against v1 and later GOAT 2; Claude stream-json control protocol notes (Agent SDK subtypes) for Part 2. |
| E host | `goat2_host` | `goat2-host` (+ MCP module) | One process tying it together: thread store + Codex driver + per-thread mailbox/lane + caps (4 runs / 2 starts / 4 children / depth 1) + follow-up modes + child wake + restart settlement + MCP (`rmcp`, v1 agent-surface shape, 10 paths in PRD `mcp.md`) + WebSocket API for the UI (`subscribeCards`, `subscribeThread`, commands) on 127.0.0.1 with a token. Stall recorder from day one. |
| F ui | `goat2_ui` | `apps/web`, `packages/*` (TS) | The Paper look (see `docs/DESIGN.md`), wired to the host WebSocket API through TS types generated by goat2-contracts. Bot home (rail with main bot + "…", pinned tiles, bot chat, right panel with worker threads), thread view, send-first cold start. |
| G desktop | `goat2_desktop` | `apps/desktop`, `scripts/` | Electron shell that spawns and supervises `goat2-host` (target: attach if this machine's host already runs, never a second one), loads the UI, and packages **GOAT 2 (Dev)**: `/Applications/GOAT 2 (Dev).app`, bundle id `si.goat.goat2.dev`, data dir `~/.goat2-dev`, ad-hoc signed is fine. `scripts/build-dev-app.sh` rebuilds and reinstalls from current `goat2`; run it after every merge into `goat2` so the owner can keep using the latest build. |

## Paper is part of Part 1
Part 1 ships the Paper look, not a throwaway test screen (historical Part 1 UI note; see the root `DESIGN.md` and `docs/DECISIONS.md` for current UI rules).
Lanes do not edit Paper: if a board is missing a state you need, ask the owner (`aside session queue`).

## GOAT 2 (Dev) build
- Built and installed by lane G's `scripts/build-dev-app.sh`, run in a GOAT thread (never in Aside bash).
- Fast by default (Tier 1 above): no test suites; `--with-tests` opts into the full test gate.
- Separate from GOAT v1 Nightly: own app name, bundle id, data dir `~/.goat2-dev`, host port.
- After each merge into `goat2` that touches host/ui/desktop, the merging lane runs the script (or asks
  lane G) and reports the installed version (`goat2` commit hash shown in the app's About/title).


- **UI without a Paper board (owner 2026-11-30):** do not wait for Paper. Build from the root `DESIGN.md` + GOAT 1 UI code (file:line provenance). See docs/DECISIONS.md.
