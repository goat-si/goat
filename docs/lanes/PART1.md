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
- Caps: 4 concurrent runs, 2 concurrent starts, 4 children per bot, depth 1.
- One Codex app-server process per thread; idle 10 min -> stop. Agent commands under `nice -n 10`.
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
- Branch and worktree: `goat2_<lane>` at `~/Developer/goat2_<lane>`, based on `goat2`.
- One shared Rust build cache: **kache** (global `rustc-wrapper = "kache"` in `~/.cargo/config.toml`). Never override
  `RUSTC_WRAPPER`, never re-enable `CARGO_INCREMENTAL`. Other hosts: `cargo install kache --locked && kache init &&
  kache doctor --probe` before building. Report `kache stats` hit rate in PRs.
- Toolchain 1.95 (`rust-toolchain.toml`). `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` (tests are linted too), `cargo test -p <crate>`.
- **Disk (owner rule 2026-11-29): follow `AGENTS.md` "Worktrees, disk and caches"** at the repo root. Short form:
  no `.dSYM` (dev/test `debug = false`: kache bundles any debug info into .dSYM; one-off `CARGO_PROFILE_DEV_DEBUG=line-tables-only` then `cargo clean -p <crate>`); builds only in the fixed folders (merge `~/Developer/goat2`, your lane worktree,
  one reused review worktree `~/Developer/goat2_review` per machine, `~/.cache/goat2/devbuild`, scratch under
  `~/.cache/goat2/scratch/<lane>/`), never a `/tmp` clone or a fresh `CARGO_TARGET_DIR`; run
  `scripts/disk-preflight.sh` before heavy commands (refuses below 40 GB free: stop and ask the owner); when the
  lane ends, `scripts/sweep-lane.sh ~/Developer/goat2_<lane> --yes` removes its worktree and target.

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

## Delivery (owner rule 2026-11-28: merge locally now, remote CI later)
- **Merge v4: who lands what, and the desk's batch train (owner 2026-12-04, supersedes Merge v3 of 2026-12-03;
  where older bullets below disagree, this block wins). Procedure, READY format and numbers:
  `docs/operations/landing-speed.md` (it wins on trains).**
  1. **Docs-only and TS-only lanes land themselves** right after the review APPROVE on the exact head:
     `bash <(git show origin/goat2:scripts/lane-merge.sh) <branch> "<what; APPROVE sha>"` from the clean worktree
     (pen-cc VMs through the goat2-relay origin). They never wait for a train.
  2. **Any Rust change goes to the landing desk** (one standing thread on mac-studio with the warm Cargo target): the
     lane pushes, sends READY (landing-speed.md section 3) and ends. CI workflows, `scripts/lane-merge.sh`,
     `rust-toolchain.toml` and workspace-wide `Cargo.lock` changes go to the desk as a train of one.
  3. **One batch train per landing.** The desk lands every waiting READY together with
     `scripts/lane-merge.sh --batch <branch>@<sha> "<what>" ...`: one squash commit per branch on origin/goat2, one
     gate on the combined tip, one push, one CI run for the whole train. Red gate: it bisects by squash, names the
     squash that broke and pushes nothing; the desk drops that branch (and branches stacked on it) and reruns. A red
     CI on a pushed train is bisected the same way, by squash commit.
     **Precheck first (owner 2026-12-05):** before the long macOS gate the desk runs `scripts/train-precheck.sh
     <branch>@<sha> ...` on an idle Linux machine (cc-12/13/14, GOAT task; it needs a GOAT 1 checkout at V1_REF for
     the v1 lift check, landing-speed.md 4.3): the same squashes on origin/goat2, only
     the compile and the cheap combined checks (contracts tests, typecheck, ratchets, v1 lift, markers), every
     offender named and dropped; no lock, no push. The desk bounces the offenders and gates the rest. The gate itself
     runs that cheap stage right after `cargo check` and before clippy and the long tests (landing-speed.md 4.4).
     **Desk B pre-gates on Desk A's candidate (owner 2026-12-05):** Desk A runs every train with
     `--publish-candidate deskA`; an idle Desk B gates the next Rust train with `--batch --on-candidate deskA ...`
     on top of Desk A's in-flight tip and lands it as a fast-forward, without re-gating, only if goat2 becomes exactly
     that candidate; otherwise it prints DISCARDED, pushes nothing (exit 5) and reruns as a normal train
     (landing-speed.md 4.8). Flake rule unchanged: isolated 3x rerun, then `GOAT2_MERGE_SKIP_TESTS` + a deflake lane.
     **Sharded long stage (owner 2026-12-05, opt-in):** `--batch --shard local:2[,jun@macbookpro2]` runs the long
     test stage as one queue over two slots on the desk and every idle shard Mac (same verdict rules; every red binary is
     rerun alone 3x on the desk itself; landing-speed.md 4.4 and section 7 row 10).
     **Resumable rounds (owner 2026-12-05):** `--batch` records every passed stage by its inputs (Rust inputs = paths
     outside `RUST_FREE`; per test binary with `--shard`), so a rerun with one more skip, or after a TS/docs-only goat2
     move, keeps what passed; every red binary gets 3 isolated reruns before it can fail the round.
  4. **Push early when others depend on you.** A lane whose work other lanes build on pushes its branch as soon as
     the shared part is stable, so dependents start from it; after it lands they rebase onto goat2.
  5. **Do not wait for CI on a base that is red for a recorded reason** (the failing job and the lane fixing it are
     written down): land, and judge your run by the failures the recorded red does not explain.
  6. Conflict: merge origin/goat2 into the branch, fix, rerun (or re-send READY). A conflict fix gets no new review
     unless it changes behaviour in the thread store/log, secrets, mesh/Pen or CUA permissions; then one light
     check, and only P0/P1 block.
  7. The gate is lane-merge.sh's diff-scoped gate. The coordinator runs one full post-push sweep about every 3 hours
     (lidge + mac-studio); a red sweep is fixed forward by the merge that broke it.
  8. One review round by default. P0 blocks. P1/P2 are judged by the lane: fix them when they break normal use or
     are cheap, otherwise list them in the merge message. P3 and below are ignored.
  9. GitHub Actions: formatting, clippy, typecheck, ratchets, Pen, hygiene and all four test suites fail their jobs
     when red (no `continue-on-error` muting). Rust runs as `Rust lint` plus parallel `Rust tests (<shard>)`
     jobs, so a lint red never hides test results; the aggregate `Rust` check is red unless all are green. A
     `goat2` push run is never cancelled by a later push: one runs, the newest push waits, so every landed tip
     gets a finished result.
  10. After the push the squash SHA is reported (the desk tells each lane; a self-landing lane uses origin.report or
     thread.report_result) and the lane ends.
  11. Desk rules for pipelined trains, candidate conflicts, moving tips, flakes, sharding and ratchets: `docs/operations/landing-speed.md`.
- **Speed rules (owner 2026-11-30 "squash, it is too slow"):**
  1. **Squash only.** Every merge goes through `bash <(git show origin/goat2:scripts/lane-merge.sh) goat2_<lane> "<what>"`
     (always the current script from goat2). No `git merge --no-ff` into goat2 any more; the manual block below is
     for a broken script only, and then you squash by hand (`git merge --squash`).
  2. **3-tier smart verification (owner 2026-12-01, replaces "affected scope").**
     - **Tier 1, local Dev build: test-exempt.** `scripts/build-dev-app.sh` builds, signs, checks the fuses and
       bundle, and installs without running test suites (~2-3 min warm); `--with-tests` restores typecheck,
       `cargo test --workspace --locked` and the macOS FSEvents test.
     - **Tier 2, `$cxc-loop` and `lane-merge.sh`: diff-scoped.** No Rust change (nothing under `crates/`, no
       `Cargo.toml`/`Cargo.lock`) runs no cargo: `pnpm -r typecheck` when TS changed, `pnpm check:ratchets`, the
       marker check. A Rust change runs `cargo fmt --check`, `cargo check --workspace --all-targets --locked` and
       clippy + `cargo test -p` for the touched crates only (root manifests alone: the workspace check only).
     - **Tier 3, coordinator: periodic full batches.** The coordinator runs `cargo test --workspace` (or
       `lane-merge.sh --full-tests`, same as `GOAT2_MERGE_FULL=1`) on lidge (Linux) and mac-studio (macOS); a red
       batch is fixed forward by the lane whose merge broke it.
  3. **Small slices, merge often.** One reviewable change per slice (aim: under ~400 changed lines); merge it the
     moment its review passes instead of stacking slices on one branch.
  4. **Review by risk, at most two rounds (owner rule 2026-11-30, replaces the old round rule).**
     - **Full independent review** only for risky code: thread store / log / fold, secrets and redaction, mesh / Pen /
       control (raft), computer use and screen_run, keyed MCP / idempotency, process/sandbox/permissions, contracts.
     - **Light check** (one quick reviewer pass, or none when the gate + a screenshot/e2e proves it) for UI-only, test-only,
       docs-only, provenance-only and small fix-forward slices.
     - **Max two rounds.** Round 2 happens only if round 1 found a P0/P1. Only P0/P1 block; every P2/P3 merges and is fixed
       forward in the next slice (a P2 never holds a merge). No third round: if round 2 still finds a P0/P1, split off and
       merge what passed, and send the owner the open item.
     - **Every review answers "what does GOAT 1 do here that this slice doesn't?"** (cite v1 `file:line` at the pin): missed
       v1 conditions, half-merged features and cross-lane halves are the bugs reviews kept missing (G12, G16).
  5. **Host changes are checked on macOS and Linux.** A squash that touches `crates/goat2-host` (or a crate it depends on)
     merged from a Linux machine gets a post-merge `cargo build -p goat2-screen-cell && cargo test -p 'goat2-host*'` on macbookpro2 within the hour (the glob also takes every goat2-host-* crate split out of goat2-host, PART_HOT) (owner 2026-11-30: mac-studio is reserved for lane G's Dev build gate and its own lanes; its load hit 37-40 on 16 cores from parallel post-merge checks and turned timing tests red). Any Mac gate or check waits while the 1-minute load is above the machine's core count, and from a
     Mac a post-merge run on a Linux lane machine; the merging lane owns any OS-only red it finds (fix forward at once).
   - **Where heavy work runs (owner 2026-11-30, revised 23:15: pen-linux is CI-only).** Builds and test runs go to the
     strongest idle machine of the right OS, not to the lane's own machine: Linux full gates (`lane-merge.sh` whole
     workspace, `cargo test --workspace`), Linux post-merge checks, load/flake loops and Android builds run on **lidge
     only**. **pen-linux is reserved for CI** (the lidge-ci self-hosted runner pool for goat, opencodex, goat-cu, direction-board, ima2-router): no lanes, gates, post-merge checks or load loops there, so CI keeps its CPU; do not ssh coding work to it. The pen-cc-01..05
     VMs (4 cores, 15 GB each) take reviews, TS/web/desktop unit tests, typecheck and single-crate checks, not
     whole-workspace Rust builds. macOS-only work stays on Macs: the Dev app build on mac-studio, macOS post-merge on
     macbookpro2. Lanes without GitHub credentials (pen-cc VMs) merge from a worktree of `~/Developer/goat2` whose
     `origin` is the token-free relay `goat2-relay:goat2-relay/goat.git` on lidge; never add a github.com remote or a key
     there. The 1-minute-load rule applies everywhere.
  6. **Split features ship behind a switch.** When one feature lands in pieces across lanes (host half + web half), the
     first piece ships disabled (a host capability or settings flag) until the last piece lands, so a half feature is
     never what the person sees (G12 lost text because the web half landed alone).
  7. **Look at it after the Dev build.** Lane G, after each Dev install, opens the changed user-visible surfaces once
     (screenshot) and pings the owning lane on anything wrong; the hourly gap audit stays as the second net.
- **Fast merge = `scripts/lane-merge.sh` (owner rule 2026-11-29 ~21:00 KST, use it from now on).** From your clean lane
  worktree, after the fresh review PASS and with `goat2_<lane>` pushed:
  `scripts/lane-merge.sh goat2_<lane> "<what; review PASS sha>"`. It
  0. **owns its checkout for the whole run** (2026-12-07): before it reads or moves the checkout it takes
     `<git dir of the checkout>/goat2-lane-merge.lock` (owner file: pid, host, start time, what it lands) and keeps it
     through squash, gate, push, post-push checks and replant, until its exit trap has put the checkout back (also on
     failure and Ctrl-C). A second run in the same checkout prints `waiting: another landing owns this checkout ...`
     and touches nothing until then; with `--no-wait` (`GOAT2_MERGE_NO_WAIT=1`) it prints `BUSY: ...` and exits 7.
     A holder whose pid is gone (or reused) is taken over. Other worktrees are not affected. The machine lock below
     covers only the push, so a free `/tmp/goat2-merge.lock` never meant the checkout was idle: on mac-studio two
     landings in `~/Developer/goat2` at once moved HEAD under each other's gate. In a merge checkout land only
     through `lane-merge.sh`; never `git checkout`/`rebase` there by hand: a gate whose HEAD moved under it stops
     with `CHECKOUT CHANGED UNDER THE GATE` (exit 1, nothing pushed, checkout left as found);
  1. **squash-merges**: one commit `goat2_<lane>: <what> (squash of goat2_<lane>@<sha>)` on top of origin/goat2
     (no merge commits; a branch that does not merge cleanly stops: merge origin/goat2 into it, fix, push, rerun);
  2. runs **the diff-scoped smart gate with no push lock held** in your own worktree (Speed rule 2 above;
     `--full-tests` for the whole workspace), so every machine gates in parallel;
  3. takes this machine's lock + the cross-machine ref lock **only to push** (seconds). If goat2 moved meanwhile and
     the new commits share **no path** with yours, no manifest of the same class on both sides (Rust: `Cargo.toml`,
     `Cargo.lock`, `rust-toolchain.toml`; Node: `package.json`, `pnpm-lock.yaml`, `pnpm-workspace.yaml`; the Node
     files Rust tests read, `pnpm-lock.yaml`, `pnpm-workspace.yaml`, `apps/*-helper/package.json` and
     `packages/secret-redaction/package.json`, count in both classes; Desk B 2026-12-05) and not
     `crates/goat2-contracts/` on both sides, it cherry-picks onto the new goat2 and pushes **without re-gating**,
     then runs a post-push compile check (`cargo check --workspace --all-targets`, `pnpm -r typecheck`). Otherwise it
     re-gates on the new goat2 (outside the lock) and retries, up to 4 rounds;
  4. replants your lane branch on the new goat2 (squash leaves your old commits behind; newer local commits are
     rebased) and pushes it with a lease.
  **POST-PUSH CHECK RED (exit 2) = your merge broke goat2: fixing it forward is your top priority, tell the owner.**
  Exit 1 = nothing pushed (gate failed, conflict, or 4 rounds lost): fix or rerun. The lane branch is yours to
  rewrite (`--force-with-lease`); `goat2` itself is never forced. The block below is the manual fallback only.
  **Batch train (desk):** `scripts/lane-merge.sh --batch goat2_<a>@<sha> "<what a>" goat2_<b>@<sha> "<what b>" ...`
  does the same per squash in the order given, with one gate, one push and the same lock and fast path; red gate =
  `BROKEN BY squash <k>` and nothing pushed; lane branches are not replanted. Fixture test: `scripts/test-lane-merge.sh`.
- Manual fallback (only if the script cannot run): commit on `goat2_<lane>` and push it. When green locally, merge
  into `goat2` **locally**, one merger at a time:
  ```sh
  scripts/disk-preflight.sh || exit 1    # AGENTS.md: refuse below 40 GB free (before the lock, never under it)
  L=/tmp/goat2-merge.lock; ME="goat2_<lane> $$ $(hostname -s)"
  until mkdir "$L" 2>/dev/null; do sleep 5; done; echo "$ME" > "$L/owner"
  cd ~/Developer/goat2
  # Cross-machine lock (owner 2026-11-29): one ref on GitHub, taken atomically, so merges on different Macs/Linux
  # never race each other's push. The lock value is a unique commit (same tree as origin/goat2) naming the owner.
  RL=refs/locks/goat2-merge
  git fetch -q origin goat2
  RLV=$(git commit-tree "$(git rev-parse 'origin/goat2^{tree}')" -m "goat2-merge-lock owner=$ME at=$(date +%s)")
  until git push -q --force-with-lease="$RL:" origin "$RLV:$RL" 2>/dev/null; do
    # stale lock (holder died): steal only if it is older than 60 minutes, and only with a lease on its exact value
    OLD=$(git ls-remote origin "$RL" | cut -f1)
    if [ -n "$OLD" ] && git fetch -q origin "$RL" 2>/dev/null \
       && [ $(( $(date +%s) - $(git log -1 --format=%ct FETCH_HEAD) )) -gt 3600 ]; then
      git push -q --force-with-lease="$RL:$OLD" origin "$RLV:$RL" 2>/dev/null && break
    fi
    sleep 15
  done
  release() { git push -q --force-with-lease="$RL:$RLV" origin ":$RL" 2>/dev/null; if [ "$(cat "$L/owner" 2>/dev/null)" = "$ME" ]; then rm -rf "$L"; fi; }   # releases only YOUR locks (remote: lease on your value); never fails
  cleanup() { set +e; trap - ERR; git merge --abort 2>/dev/null; git reset -q --hard origin/goat2; release; }   # set +e: every step runs even if one fails
  set -o pipefail                        # never pipe a gate into rg/tail without it
  set -e                                 # stop at the first failing gate (with the trap below)
  trap 'echo "GATE FAILED: $BASH_COMMAND"; cleanup; exit 1' ERR   # drop the merge, release, and EXIT: never run later gates or the push
  git fetch -q origin goat2
  git reset -q --hard origin/goat2
  git merge --no-ff goat2_<lane> -m "merge goat2_<lane>: <what>"
  pnpm install --frozen-lockfile         # engine helpers' Node deps (goat2-engine-sdk tests need them)
  cargo fmt --check                      # one gate per line: in bash, a failing command that is not
  cargo clippy --workspace --all-targets -- -D warnings  # the last of an && chain does NOT fire the ERR trap; --all-targets lints tests too
  cargo test --workspace
  pnpm -r typecheck                      # the TS side must stay green too
  if git grep -n -E '^(<<<<<<<|\|\|\|\|\|\|\||=======|>>>>>>>)( |$)' -- . ':!design'; then cleanup; exit 1; fi   # no conflict markers (diff3 too); `! cmd` never fires ERR
  git push origin goat2                  # plain push, NEVER force. With the cross-machine lock a rejection should not
                                         # happen; if it does (someone pushed without the lock), cleanup and redo.

  # Push rejected? If the only new origin commits are docs-only (every changed path under docs/,
  # or a *.md / AGENTS.md file: `git diff --name-only HEAD~1..origin/goat2` after fetch shows nothing else), redo the
  # merge on the new origin and push WITHOUT rerunning the code gates (the conflict-marker check still runs).
  # Any code change on origin -> cleanup and rerun everything. (owner 2026-11-29)
  trap - ERR; release
  ```
- **Both OSes before merging (owner rule 2026-11-29 ~21:30 KST):** a lane on Linux (lidge) runs its changed crates'
  tests on a Mac too (`ssh mac-studio`, scratch worktree of its branch under GOAT's managed worktrees), and a lane on a
  Mac that touches OS-facing code (file watching, sockets, processes, paths) runs them on lidge. P3-F's file watcher
  passed on Linux and turned goat2 red on every Mac (FSEvents), blocking all Mac gates and the Dev build.
- **Token-free lane machines (owner 2026-11-30):** `pen-linux` (32 cores, Linux), `pen-cc-01`..`05` (4 cores each,
  Linux), `macmini` and `macbookair` have no GitHub token. Their `~/Developer/goat2`
  `origin` is the git relay on lidge (`goat2-relay:goat2-relay/goat.git`, reached through Pen); the relay's
  pre-receive hook pushes every update to GitHub first and accepts it only if GitHub did (goat2 plain, other refs
  with a lease), so fetch, push and `lane-merge.sh` work unchanged. Only `goat2*` branches and the merge lock go
  through it. v1 is a blobless clone at `~/Developer/goat`; `~/Developer/codex` is not there (ask the owner).
  `macbookair` cannot link Rust (Command Line Tools older than its SDK): TS-only lanes there. These machines reach
  `juns-macbook-pro-origin`, `mac-studio`, `macbookpro2` and `lidge` by those ssh names (Pen).
- **Model mix (owner 2026-11-30):** lanes on the token-free machines run on Claude Opus 5.5 (replaces Kimi K3.1 Pro, owner 2026-11-30) at effort `max`
  (`kimi/k3.1-pro`) and send implementation, research and review subagents to `gpt-6.1-terra`.
- **Stacked start (owner 2026-11-30):** a lane whose gate lane has not merged may start from the gate's branch
  head (worktree baseRef = the gate branch). Build on it; when `squash of <gate branch>` lands on origin/goat2,
  rebase onto origin/goat2 (dropping the gate's commits) and continue. Never merge before the gate merges; if the
  gate branch moves, rebase onto its new head. Lanes on token-free machines: keep planning, integration, review
  decisions and merges on the lead model, send implementation/research/tests/reviews to `gpt-6.1-terra` subagents
  with disjoint file sets; talk to other lanes with goat `thread.send` (hosts `juns-macbook-pro-origin`,
  `mac-studio`, `macbookpro2`, `lidge`); owner questions and `docs/structure/` rows go to lane G (host
  `juns-macbook-pro-origin`, `mcp:c355676a-7fca-48ea-80ed-c6263699fd34`) to relay.
- **Lanes run on several machines (owner rule 2026-11-28 ~23:45 KST):** this Mac was overloaded (load 57 on 18
  cores), so lanes are spread over `mac-studio` and `macbookpro2` (both have `~/Developer/goat2` and
  `~/Developer/goat` with v1 `916b5ccc`). Each machine merges in its own
  `~/Developer/goat2` checkout (one landing at a time: `lane-merge.sh`'s checkout lock, step 0 of "Fast merge")
  under its own `/tmp/goat2-merge.lock` for the push; across machines the **non-force push** is the
  lock (GitHub accepts only a fast-forward of `goat2`). Never `--force`/`--force-with-lease` on `goat2`.
  Heavy commands (cargo test --workspace, pnpm build, Playwright) run on the lane's own machine only.
- **Public repo hygiene** (owner rule 2026-11-29): this `goat2` repo is public — never put third-party/proprietary source analysis here or deploy internal UI prototypes to a public host; keep those in the design PRD.
- **History restarted 2026-11-29**: public `goat2` began again as one clean commit (`3971402`); the old history and
  every old `goat2*` branch are in the private `goat-si/goat2-archive`. Never push a branch containing old-history
  commits to `goat-si/goat` (move work with `~/Developer/goat2-reset/rebase-lane.sh e7a5c79ecf5d6c14f4e7b19b3ad09bfe8dface31`).
- **Stale-lock test (owner 2026-11-29):** a dead PID in a lock's `owner` file proves nothing (agent shells exit after
  every command while the review keeps running). A review lock is stale only if `lsof +D ~/Developer/goat2_review`
  shows no process AND its `owner` file is older than 30 minutes; write `<lane> <thread id> <date +%s>` into it.
- The lock is a directory with an `owner` file. **Never `rmdir`/`rm` a lock you did not create** (a failed `mkdir`
  means someone else holds it). Builds never run in `~/Developer/goat2`; lane G builds in its own detached worktree.
- Never leave an unpushed merge in `~/Developer/goat2` when you release the lock (a later lane would push it
  under its own name). Informational steps go before taking the lock, never under the lock with `set -e`.
- Merge only after a **fresh independent review passes** on the exact lane head (findings fixed or rebutted with
  evidence). Green tests alone are not enough.
- `goat2` must always build: every merge passes its smart gate, and the coordinator's periodic
  `cargo test --workspace` batches (Linux + macOS) and `pnpm -r typecheck` stay green. A
  contract change that breaks another lane's code is announced to that lane before merging, and the fix lands
  right after (or in the same merge if small).
- Then rebase your lane branch on the new `goat2`. Remote CI and PRs come later. Never touch `dev`.
  Author `JUN <jun@lidgeai.com>`.

## Lanes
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
Part 1 ships the Paper look, not a throwaway test screen (historical Part 1 UI note; see `docs/DESIGN.md` and `docs/DECISIONS.md` for current UI rules).
Lanes do not edit Paper: if a board is missing a state you need, ask the owner (`aside session queue`).

## GOAT 2 (Dev) build
- Built and installed by lane G's `scripts/build-dev-app.sh`, run in a GOAT thread (never in Aside bash).
- Fast by default (Tier 1 above): no test suites; `--with-tests` opts into the full test gate.
- Separate from GOAT v1 Nightly: own app name, bundle id, data dir `~/.goat2-dev`, host port.
- After each merge into `goat2` that touches host/ui/desktop, the merging lane runs the script (or asks
  lane G) and reports the installed version (`goat2` commit hash shown in the app's About/title).


- **UI without a Paper board (owner 2026-11-30):** do not wait for Paper. Build from Paper tokens/colours/window frame + docs/DESIGN.md + GOAT 1 UI code (file:line provenance). See docs/DECISIONS.md.

## Domain features and completion

New domain features start in pure-logic crates, with host and app integration at the boundary.
Done means the capability is reachable through the packaged app and live host, with zero built-but-unwired stubs. Every capability flag has a host-handler test. Keep all three seam suites and `pnpm check:ratchets` green.
