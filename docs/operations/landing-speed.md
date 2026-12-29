# Landing speed: how goat2 lands branches fast

Owner request 2026-12-04. This page is the procedure for landing work on `goat2` quickly, for a person or a
coordinator running the landing desk. AGENTS.md and `docs/lanes/PART1.md` ("Fast merge") link here; where an older
bullet there disagrees with this page about trains, this page wins. The safety rules (squash only, never force
`goat2`, the merge locks, disk preflight, review by risk) are unchanged and live in PART1.

## 0. What a PR needs before it merges (owner 2026-12-29: 3-stage Batch/Train flow)

This supersedes direct per-PR merging of feature PRs so individual PRs stop regressing `lane=full` before releases.

1. **Stage 1 — Individual PRs (Fast CI & wait):** Feature PRs run GitHub-hosted Fast CI on the exact head (`PR Fast Gate`, and `UI screenshot` for a UI change) and wait for coordinator batching — **do not direct-merge feature PRs to `goat2`**.
   - **Direct-merge exceptions:** docs-only PRs, urgent hotfixes, and CI repair PRs may still squash-merge directly (`gh pr merge --squash --match-head-commit <head>`) once Fast CI is green on their exact head.
   - **No `ci:*` labels on Stage 1 PRs.** Authors, lanes and reviewers do not add `ci:train`, `ci:rust-test`, `ci:rust-full`, `ci:web`, `ci:macos`, `ci:mobile` or `ci:full` to individual PRs unless requested by the owner or a maintainer.
2. **Stage 2 — Coordinator Batch/Train PR (`ci:train`):** The coordinator batches 5–10 waiting PRs (or a periodic batch) onto a train branch/PR with the single label **`ci:train`**. `.github/workflows/ci.yml` automatically selects ONLY changed-area tests from `git diff`:
   - Rust changes -> changed-crate Rust tests (`scripts/ci-select-rust-crates.py`, same logic as `ci:rust-test`)
   - Web/UI changes -> changed Web unit + compiled tests (`pr-web` `unit-changed`) + bounded Chromium browser tests (`pr-web-browser`, excluding `browser-perf`) via `scripts/ci-select-web-tests.py`
   - macOS / Swift / install-script changes -> `pr-macos` (`ci:macos` slice)
   - Shared core changes (`crates/goat2-contracts/**`, `packages/contracts/**`, `packages/contracts-rs/**`, `Cargo.toml`/`Cargo.lock`, `rust-toolchain*`, `pnpm-lock.yaml`, `.github/workflows/ci.yml`, core CI routing scripts) -> automatic escalation to the full PR test matrix (`ci:full` equivalent)
   - **Incremental slice reuse (`scripts/ci-slice-fingerprint.py`, `scripts/ci-slice-reuse.py`):** on same-repo PR updates (fix commits, `goat2` merges, or rebases), `Detect changed areas` checks prior completed `CI` runs on the same PR and reuses opt-in slices (`pr-rust-test:*`, `pr-rust-clippy`, `pr-macos`, `pr-web:*`, `pr-web-browser`) whose content-addressed git blob/tree fingerprint matches a prior passing run (0 runner seconds, 0 Actions cache writes). Add **`ci:no-reuse`** to disable reuse for a PR run; forks, Dependabot PRs, and Stage 3 `workflow_dispatch` (`lane=full`) never reuse slices.
   - Fix any failures on the train PR until `PR Fast Gate` is green on its exact head, then integrate cleanly into `goat2` preserving contributor `Co-authored-by:` trailers and clean commit history.
3. **The author still runs locally what Stage 1 Fast CI leaves out**, on the final head, and lists the commands and results in the PR body with a `NOT RUN:` line for the rest.

   | Touches | Run locally | Stage 2 `ci:train` auto-runs |
   |---|---|---|
   | Rust code or tests | `cargo test -p <crate>` for the changed crates | changed-crate `pr-rust-test` |
   | Shared contracts, `Cargo.lock`, `ci.yml` | `cargo clippy --workspace --all-targets` + affected tests | escalated full PR matrix (`ci:full` equivalent) |
   | `apps/web`, `apps/desktop`, web packages | the unit/browser tests of each touched package | changed `pr-web` + bounded `pr-web-browser` |
   | macOS / Swift helper / install scripts | `scripts/test-computer-use-helper.sh` / installer tests | `pr-macos` |
   | `apps/mobile-ios`, `apps/mobile-android` | the app's own build and tests | native path-filtered checks (`ci:mobile` opt-in) |

4. **Stage 3 — Pre-Nightly `lane=full`:** Run 1 official `lane=full` (`scripts/ci-full.sh <sha>`) on the `goat2` tip right before cutting a release (or to recover a red base): never per PR, and not continuously between releases.

### 0.1 Slim-PR, Test-Diet & Comment-Diet Gates (Code Over Prose)

Trust hierarchy: **Codebase design/API → Static analysis (lint/types/ratchets/CI) → Runtime/formal verification → Prose → Human review**. Non-train PR diffs are mechanically gated by `scripts/check-discipline.ts` and downward-only ceilings in `scripts/check-ratchets.ts` + `scripts/ratchets.json` (`train:` commits and merge commits skip PR-level budget checks; deletions are free):

1. **Proof vs permanent test (default = 0 new tests; `test-no-duplicate-sibling-file`, `t3-test-growth`):** Separate temporary PR proof from kept tests; prefer no new test over a bad test. Apply the **two-edit check** (breaking behavior fails the test; refactoring internals keeps it green). Keep permanent tests only for high-risk regressions existing checks miss (data loss, security/auth, races/concurrency, wire/parser breakage, cross-platform paths) — extend existing sibling files first (`// test-budget-ok: <reason>` opt-out). Non-train diffs with `>= +8` net test declarations, `>= +150` net test lines, or any new test file emit an advisory keep-bar note.
2. **Test-to-prod ratio (`test-bloat-ratio`):** Non-train PRs adding `> 100` test lines with `test_add > test_del` and `test_add > prod_add` fail unless justified (`// test-budget-ok: <reason>`); pure test refactors/prunes (`test_add <= test_del`) always pass.
3. **Behavior over markup/tautologies (`test-static-markup-or-css-class`, `test-self-assertion`):** Reject `renderToStaticMarkup`/`renderToString`, `toHaveClass`/`toHaveStyle`, Tailwind class assertions, and tautological self-assertions. Never delete real security, auth, protocol, persistence, data-integrity, or concurrency tests.
4. **Atomic PR size (`pr-oversized-diff`), Orca per-path & function caps (`orca-per-path-no-growth`, `orca-function-budget`, `no-wrapper-reexport`), & Comment Diet (`comment-history-slop`, `comment-block-over-4-lines`, `comment-bloat-ratio`):** Cap non-train diffs at `<= 500` net prod lines (`refactor:`/`debloat:` or `// pr-size-ok: <reason>`); enforce shrink-only per-path effective code caps (500L TS, 600L `.mjs`, 800L TS test/spec, 1000L Rust prod), TS function budgets (`<= 200L` / `<= 40` branches, `+25L`/`+5` tolerance on legacy over-cap functions), and zero single re-export wrapper files (`// file-size-ok: <reason>`); default to zero comments — allow only license headers, `SAFETY:`/`regex-linear-ok:`/lint suppressions, public API contracts, and unexpressible external constraints, banning >4-line comment blocks, Wave/Batch/Beta/PR-number/bare `#123` notes, AI chat leaks, dividers, `Arrange/Act/Assert`/`Phase N`/`Step N` labels, commented-out code, unlinked `TODO`s, TS JSDoc `{Type}` tags, and `> 25%` comment ratios when `> 30` comment lines are added.
5. **Downward-only bloat ratchets (`pnpm check:ratchets`):** `test-files-total`, `test-lines-total`, `test-files-over-1000`, and `comment-lines-total` only go down (`node scripts/check-ratchets.ts --lower`); raising any of these ceilings above merge-base fails CI.

## 1. What slowed us down (measured 2026-12-03)

Source: the last 60 `CI` runs on `goat2` pushes (`gh run list -R goat-si/goat --workflow ci.yml --branch goat2`,
10:39-21:50 UTC) and the job log of the one green run, 47138377133 @ `0a3dc301037`.

| Finding | Number |
|---|---|
| Runs cancelled by a newer push (`cancel-in-progress` on `goat2` pushes) | 49 of 60 (82%); 10 failed, **1 green** |
| Time between pushes | median 5.8 min, 5.4 pushes/hour; 55 of 59 gaps shorter than the 27 min Rust job |
| Rust job, green run | 27.2 min = Clippy 4.0 min + "Run core Rust tests" 21.3 min |
| Inside the test step | compile 11 min 47 s, then running 9 min 32 s |
| Test binaries | 241 binaries, 5,007 tests, run **one after another** (their run times add up to ~545 s, the whole run phase); slowest is the `goat2-host` lib binary, 100 s for 2,945 tests |
| `goat2-host` integration test targets | 83 of 304 in the workspace, each a separately linked binary |
| Other jobs (median of the 11 finished runs) | Web & Desktop 8.7 min, Mobile 9.1 min, Pen 1.2 min, Hygiene 0.2 min |
| Red step hiding later steps | 16:26-21:50 UTC every Rust job that got that far stopped at Clippy, so no Rust test ran on `goat2` for ~5.5 h |

What this means: landing one Rust branch at a time and waiting for its CI costs ~27 min per branch, and with
pushes every ~6 min the CI result almost never arrives because the next push cancels it. A red early step
(Clippy) also hides every test failure behind it.

## 2. Who lands what

| Change | Lands it | How |
|---|---|---|
| Docs only (`docs/`, `*.md`) | the lane | `scripts/lane-merge.sh goat2_<lane> "docs-only: ..."` |
| TypeScript only (nothing under `crates/`, no `Cargo.toml`/`Cargo.lock`) | the lane | `scripts/lane-merge.sh goat2_<lane> "<what; APPROVE sha>"` |
| Any Rust change | the desk | lane sends READY (section 3); desk lands it in the next train |
| CI workflows, `scripts/lane-merge.sh`, `rust-toolchain.toml`, workspace-wide `Cargo.lock` changes | the desk | a train of one (never batched; like Rust's `rollup=never`) |

## 3. Lane: the READY report

Send it to the desk (`thread.send`) when review approved the exact head and your branch is pushed. One block:

```text
READY goat2_<lane> @ <full sha>
what: <one line; becomes the squash message>
review: <reviewer> APPROVE @ <sha>   (or: light check / none, docs-only)
depends on: <goat2_<other>@<sha> | none>   (it must land first; same train is fine)
touches: <crates, e.g. goat2-host-assets> | ts | docs | manifests | contracts
local gate: <command> -> <result> on <host> at goat2 <sha>
waivers: <owner-waived test names | none>
risk: <one line | none>
```

**Push a dependency early.** A branch other lanes build on (for example `goat2_hot_w2_0`) is pushed as soon as its
interface is stable, before it lands. Dependent lanes start from its head (PART1 "Stacked start") and, when it lands,
`git rebase --onto origin/goat2 <old dependency head> <branch>`. Do not wait for the dependency's CI to start work.

## 4. Desk: one train

1. **Cut a train** as soon as the desk is idle and at least one READY waits. No minimum size, no waiting for more.
   At most **6** branches (a red train then needs at most 3 bisect steps). READYs that arrive while a train is gating
   wait for the next train; never restart a gating train to add one.
2. **Order** the train:
   1. branches others depend on, and branches touching `crates/goat2-contracts/` or a shared manifest;
   2. each stacked child right after its parent (assets -> projects, screen -> cua);
   3. the rest in READY order.
   If a parent drops out, its children drop too.
3. **Build the tip**: on detached `origin/goat2`, one squash commit per branch, in order, with the same message
   format `lane-merge.sh` writes:
   ```sh
   git fetch -q origin goat2 goat2_a goat2_b
   git checkout -q --detach origin/goat2 && BASE=$(git rev-parse HEAD)
   PARENTS="goat2_b:goat2_a"                 # child:parent pairs from the READY "depends on" lines
   parent_of() { for pr in $PARENTS; do [ "${pr%%:*}" = "$1" ] && echo "${pr#*:}"; done; return 0; }
   SKIPPED=" "
   for b in goat2_a goat2_b; do              # the train, in order
     # a child of a skipped parent is skipped too: its branch carries the parent's commits
     p=$(parent_of "$b")
     if [ -n "$p" ] && [[ "$SKIPPED" == *" $p "* ]]; then SKIPPED="$SKIPPED$b "; continue; fi
     if ! git merge --squash -q "origin/$b"; then
       git reset -q --hard; SKIPPED="$SKIPPED$b "; echo "CONFLICT $b: skipped, hand back"; continue
     fi
     git -c user.name=JUN -c user.email=jun@lidgeai.com commit -q \
       -m "$b: <what> (squash of $b@$(git rev-parse --short=11 "origin/$b"))"
   done
   echo "skipped:$SKIPPED"
   ```
   A conflicting branch and every branch stacked on it leave the train. From train 32, a READY that does not
   merge cleanly onto `refs/goat2-candidates/deskA` goes back to its lane: rebase onto the candidate and re-send
   READY. Desks resolve only trivial keep-both conflicts. Gate the clean squashes now as train Na; resolve the
   conflicts against the Na candidate in parallel and gate them as train Nb on top. Never hold clean branches for
   conflicted ones.
   **Precheck the combination first (owner 2026-12-05).** Before the long gate, the desk runs
   `scripts/train-precheck.sh goat2_a@<sha> goat2_b@<sha> ...` (the train, in order) on an idle Linux machine
   (cc-12/13/14, through a GOAT `task.create` with `isolation:"worktree"`). It builds the same squashes on the
   current `origin/goat2` and runs only the compile and cheap stages of the gate (step 4); a red combination is
   bisected by squash, the offender dropped and the rest checked again, so one run prints every branch to drop
   (`drop: <branch>@<sha>: breaks the combination ...` or `... does not apply ...`) and the train that is left
   (`train: ...`; exit 0 all green, 4 offenders). It never takes the merge lock and never pushes. The desk bounces
   the offenders (and branches stacked on them) to their lanes and gates what is left. Train 29 lost rounds of
   50-60 min each to failures of exactly this kind (a contract fixture inventory missing `identity_read`, a byte
   edit to a lifted v1 file); the precheck finds them in the compile time plus minutes.
   Measured on cc-12 (4 cores, 16 GB, warm target; train 29 replayed on 6a4b745eebd, 2026-12-05): a green
   four-branch precheck took 12 min 47 s, with the cheap stage starting 3 min in; the first red of the five-branch
   train showed 12 min 9 s after start on a cold target, where the long gate finds it after a 50-60 min round. Warm
   single checks there: `cargo check --workspace --all-targets` 87 s, `cargo test -p goat2-contracts` 56 s,
   `pnpm -r typecheck` 123 s, `pnpm check:ratchets` 24 s. Each bisect step costs one such stage (8-12 min there).
   Historically, the lift check required a pinned GOAT 1 checkout; its absence on cc-12 stopped prechecks.
   Stage 3 PR-1 retired that check. The current web flat gate runs
   `node apps/web/scripts/check-web-flat.mjs` and needs no GOAT 1 checkout or network.
4. **Gate once, on the tip**, with exactly the gate `lane-merge.sh` runs for one squash, but over the whole train
   (`BASE..HEAD`), cheapest stage first so a red train fails early (owner 2026-12-05):
   1. `pnpm install --frozen-lockfile`; **compile**: `cargo fmt --check`, `cargo check --workspace --all-targets
      --locked` (red: the gate returns 3);
   2. **cheap combined checks** (seconds to minutes; red: 4): `cargo test -p goat2-contracts` (generated drift,
      roundtrip, fixture inventory) when `goat2-contracts`, `packages/contracts-rs`, a root manifest or any crate that
      depends on `goat2-contracts` changed; `pnpm -r typecheck` when TS or contracts changed; `pnpm check:ratchets`;
      the web flat check when `apps/web/` changed; the conflict-marker check;
   3. **long stage** (red: 1): for every touched crate (plus `goat2-host` for any `goat2-host-*` crate and
      `goat2-parity` for `goat2-host`) Clippy and `cargo test -p`, after `cargo build -p goat2-screen-cell` when
      `goat2-host` is tested and `cargo build -p goat2-host --bins` when `goat2-parity` is tested; then the Pen gate
      when `pen/` changed, the mobile tests when their inputs changed.

   The whole-workspace gate (`--full-tests`) when a squash touches a root manifest or an unowned `crates/`
   path. `scripts/lane-merge.sh --batch goat2_a@<sha> "<what a>" goat2_b@<sha> "<what b>" ...` does steps 3-5 in
   one command: the squashes in order, this gate once on the tip, then the push. It stops on a squash that does not
   apply (`CONFLICT: squash k`) and, on a red gate, bisects by squash (`BROKEN BY squash k`); either way nothing is
   pushed, and the desk drops that branch and its stacked children and gates the clean train. The bisect gates each prefix only up
   to the stage that went red (compile only after a compile red, compile + cheap checks after a cheap red), so a
   red cheap check costs minutes per bisect step instead of a full test run. The loop above is the manual fallback.

   **Sharded long stage (opt-in, owner 2026-12-05; row 10 below).** Add `--shard local:2[,<ssh host>...]` (or
   `GOAT2_MERGE_SHARD`) to the `--batch` call and stage 3's `cargo test -p ...` runs through
   `scripts/lib/shard_gate.py`; without the flag the gate is unchanged. This machine and every idle shard host build
   the test binaries of the exact candidate (a shard host in its fixed `~/Developer/goat2_shard`, starting at once,
   while the desk is still in its compile, cheap and clippy stages), then one queue hands the binaries out, heaviest
   first, to every free slot (by default one test binary at a time per 8 cores and 24 GB: 2 on mac-studio and
   macbookpro2, 1 on macmini; `local:<n>` overrides; a third slot gained nothing on macbookpro2). The verdict rules
   stay the serial gate's: per binary the exit code and the final
   `test result:` lines; a red on a shard host runs again on the desk and only the desk's result counts; every red
   binary (up to 6) has its failing tests rerun alone three times on the desk, and three greens print
   `FLAKE (not blamed): <binary> (<tests>)` with the round green: report it to a deflake lane. A binary that fails a
   rerun (or more than 6 red binaries) is a red gate and the train bisects as before. A shard host is skipped (its binaries
   run elsewhere) when any cargo runs there, its 1-minute load is above its core count, `disk-preflight.sh` refuses,
   its `goat2_shard` worktree is not clean (the tool never resets or cleans it), it is unreachable, it runs another
   OS than the desk (`cfg(target_os)` changes the test set, so Linux machines never shard a macOS gate), or it is
   the owner's daily MacBook Pro. Logs: `/tmp/goat2-shard-<sha12>/run.log` (live), one log per test binary under
   `/tmp/goat2-shard-<sha12>/<host>/` and `summary.tsv` (verdict, seconds, host, binary, failing tests).
   Differences from the serial gate: every binary runs (`--no-fail-fast`) instead of stopping at the first red, so a
   red round names all red binaries; examples are compiled by `cargo check --all-targets` but not built by the
   test pass; doc tests are one unit (`cargo test <selection> --doc`); a binary without a `test result:` line
   (`harness = false`, none today) counts as red.
   Shard hosts: Desk A (mac-studio) uses `--shard local:2` (its ssh key is not authorized on macbookpro2 or macmini;
   once the owner adds it, `--shard local:2,jun@macbookpro2`). Desk B (macmini) uses `--shard local,jun@macbookpro2`
   (`jun@mac-studio` too when Desk A is idle; the tool checks). macmini is not a shard host: a shard target holds about
   30 GB of test binaries and macmini has about 60 GB free.

   **Resumable rounds (owner 2026-12-05: a round never starts over for what does not invalidate what passed).**
   With `--batch` every stage that passes is recorded on the desk machine (`~/.cache/goat2/gate-cache`,
   `GOAT2_MERGE_CACHE_DIR`; `GOAT2_MERGE_NO_CACHE=1` turns it off; entries older than 7 days are dropped), keyed by
   what it read: compile and clippy by the hash of every path outside `RUST_FREE` (the Rust inputs), the cheap stage by
   the tree and its base, the long tests per test binary and package
   selection (a `--batch` train always runs its long tests per binary through `scripts/lib/shard_gate.py`, one at a
   time on the desk unless `--shard` adds slots or hosts). Rerunning the same train therefore reruns only what changed:
   - adding a test to `GOAT2_MERGE_SKIP_TESTS` keeps every binary that passed, and a binary that ran to its end red only
     in tests now skipped counts green without running (`resume: <binary> counts green: ...`); a green recorded with a
     smaller skip list stays green, one recorded with a test that is no longer skipped runs again;
   - after goat2 moved only in `RUST_FREE` paths (the web, mobile and desktop apps, the TS packages crates do not read,
     `docs/`, root `*.md`, `.github/`, the v1 packages and Paper data), the new round reruns only the cheap stage: compile,
     clippy and every test binary are kept (`resume: all <n> test binaries passed before on the same Rust inputs`);
   - stopping a round keeps every binary that finished on the desk (results are written one by one; a shard host's
     results are written only after the desk confirmed that host built the same binaries).
   A red binary is never a reason to restart: every red binary (up to 6; more means a real breakage) has its failing
   tests rerun alone three times on the desk with nothing else running, three greens make it a `FLAKE (not blamed)`
   and the round stays green.
5. **Push once**, plain (never force), under the merge locks (PART1 manual fallback shows them). The push locks cover
   the push only; the whole round (squash, gate, push, post-push checks) runs under `lane-merge.sh`'s checkout lock
   (PART1 "Fast merge" step 0), so a second train or lane landing started in the same desk checkout waits
   (`--no-wait`: exits 7) instead of moving HEAD under the running gate. Never run git by hand in a desk checkout
   while a train gates there. If `goat2` moved
   since `BASE` and the new commits share no path, manifest or contracts with the train, rebase onto it and push
   without re-gating (the `lane-merge.sh` fast path rule); otherwise re-gate, except for the following desk rule.
   If `goat2` moves during a Rust gate only through TS/docs-only squashes (no `crates/`, `Cargo.*`, or
   `packages/contracts`), let the round finish. When green, replant onto the new tip and rerun only
   `pnpm -r typecheck`, `pnpm check:ratchets` and `node apps/web/scripts/check-web-flat.mjs`, then land. Restart the
   round if new squashes touch Rust/contracts or the replant conflicts. TS/docs lanes keep self-landing during gates.
6. **CI once, on the tip.** Since lane `goat2_ci_fast` a push to `goat2` runs only the fast checks (Repo Hygiene,
   `Fast TypeScript checks`, `Fast Rust check`): the train's local gate is the real gate, the push run a smoke
   check. The full suite (Rust tests, Pen, Web & Desktop, Web browser, Mobile) runs only when dispatched on an exact
   commit: `scripts/ci-full.sh <sha>` (`ci.yml lane=full`; `--lane rust|web|mobile|pen` for one area). A release
   needs a green full run on its exact SHA (docs/RELEASE.md "Full CI before a release"); the desk dispatches one
   whenever it wants evidence for a tip, and a dispatched run is never cancelled by a later push. A later push
   no longer cancels a running `goat2` push run either: one runs, the newest push waits (an older waiting run is
   replaced). Find a dispatched run on its pinned branch (`gh run list -R goat-si/goat --workflow ci.yml --branch
   ci/full-<sha12> --event workflow_dispatch -L 1`) or a push run and record its `headSha`:
   `gh run list -R goat-si/goat --workflow ci.yml --branch goat2 -L 3 --json databaseId,event,headSha,status,conclusion`.
   Push runs share one group, so a newer pending push run replaces an older pending one. That is fine: a run counts for the train
   only when `status` is `completed`, `conclusion` is `success` or `failure` (never `cancelled`, `skipped` or
   `timed_out`) and its `headSha` contains the train (`git merge-base --is-ancestor <train tip> <headSha>`). If no
   such run exists yet, dispatch again after the running one ends.
7. **Do not wait for CI before the next train.** Gate the next train while CI runs; push it when ready. A red result
   is bisected over every squash since the last green tip.
8. **Desk B pre-gates the next Rust train on Desk A's candidate (owner 2026-12-05).** Desk A always runs its train
   with `--publish-candidate deskA`: each round publishes the tip it gates as `refs/goat2-candidates/deskA` on
   origin (never `goat2`) and withdraws it when the round ends (after the push, on a red gate before the bisect, on
   any exit; a re-gate round republishes). When Desk B (macmini) is idle while Desk A gates, it gates the next Rust
   train on top of that candidate instead of waiting:
   ```sh
   bash <(git show origin/goat2:scripts/lane-merge.sh) --batch --on-candidate deskA goat2_c@<sha> "<what c>" ...
   ```
   It builds its squashes on the candidate and runs the full gate for its own squashes (`candidate..tip`; Desk A's
   squashes are Desk A's gate). Green: it waits without the lock (`GOAT2_MERGE_CANDIDATE_WAIT`, default 90 min)
   while the candidate is still in flight, then lands **only if `origin/goat2` equals the candidate exactly**: the
   gated train goes on as a plain fast-forward, without re-gating, under the usual locks. Anything else (Desk A
   landed a different tree, for example through the fast path or with a branch dropped; the candidate was withdrawn or
   replaced; the wait ran out; no candidate is published) prints `DISCARDED: <why>`, pushes nothing and exits 5:
   Desk B reruns the train as a normal `--batch` train on the new `goat2` (its warm target makes that rerun cheaper).
   Precheck Desk B's train first too (`scripts/train-precheck.sh`, against `origin/goat2`).
   Disjoint trains are the best fit: a Desk B train that edits what Desk A's train edits is gated on the candidate
   all the same, so the result is valid exactly when Desk A lands that tree.
   For conflicts, pipeline the clean Na and rebased Nb trains as in step 3.
9. Tell each lane its squash SHA. The lane ends; the desk keeps the queue.

## 5. Red on the tip: bisect by squash

Each squash is one commit, so bisect with the one failing command, locally, never with full CI:

```sh
git bisect start <red tip> <last green or BASE>
git bisect run sh -c '<the failing command, e.g. cargo test -p goat2-host-assets --lib some::test>'
git bisect reset
```

- The first bad squash is the culprit. If the failure only shows when two squashes meet, the later one is the
  culprit and its lane owns the interaction.
- Not pushed yet: rebuild the train without it and without every branch stacked on it. Pushed: revert the culprit
  together with every later squash that depends on it (its stacked children, or a squash that no longer builds without
  it), newest first, in one push (`git revert --no-edit <child sha> <culprit sha>`, never force); or fix forward
  when a one-line fix is obvious and faster. Check the reverted tip with the failing command before pushing.
- Only the culprit and its dependents go back to their lanes. Everything else stays landed.
- Clippy or compile red: the failing file names the squash; skip bisect.
- A test that fails once and passes alone is a flake, not a culprit (rule unchanged): rerun it in isolation three
  times; if it passes, land the train with `GOAT2_MERGE_SKIP_TESTS="<full test path>"` (named in the squash message)
  and report each such test once to a deflake lane. Since train 30, a round whose only reds pass all three isolated
  reruns lands without another full round. Never rerun the whole long gate to "see if it passes". With `--shard` the
  gate does the three isolated reruns itself; adding the test to `GOAT2_MERGE_SKIP_TESTS` and rerunning the train keeps
  every result that passed (resumable rounds, section 4.4).
- A desk may raise a downward-only ratchet in its own squash to land a train. The lane that caused the increase
  moves the code back out (for example, integration tests from `crates/goat2-host/src` to `tests/`) and lowers
  the ratchet in a small follow-up READY. Fix a ratchet red on the `goat2` tip immediately with a comment/test-move
  fast-path squash so TS self-lands are not blocked.
- Test fixtures never copy OS platform binaries: on macOS a copied `/usr/bin/ssh` is SIGKILLed. Symlink the binary
  and probe that it starts.

## 6. Known-red base

If `goat2` is red for a reason already recorded (backlog or coordinator ledger) with a lane fixing it, do not wait.
Land trains and judge them by **new** failures only: compare the failing jobs/tests with the recorded ones. Fix the
known red first when it is an early step (Clippy, compile): it hides every later failure (section 1, 5.5 h).

## 7. Further speedups, ranked

| # | Change | Expected gain | Effort |
|---|---|---|---|
| 1 | A tip CI that finishes: dispatch after each train (section 4.6), or stop cancelling running `goat2` push runs (GitHub keeps one running + one pending per group) | from 1 finished run in 60 to one per CI cycle | done: `goat2` push runs are no longer cancelled (lane `goat2_speed_ci_batch`) |
| 2 | Rust tests sharded across runners, lint separate (lane `goat2_speed_ci_batch`) | Rust 27 min -> 8 min 15 s after job start on a green branch run (47218392872; slowest shard 8 min 7 s), 12 min 22 s with every cache cold; tests run even when Clippy is red | done: `Rust lint` + 7 `Rust tests (<shard>)` jobs (`scripts/ci-rust-tests.sh`; the `engines` shard and the `coverage` check came on 2026-12-12, when 19 workspace crates turned out to run in no shard) + aggregate `Rust` |
| 3 | One integration test binary per crate (`tests/it/main.rs` + modules): `goat2-host`'s 83 first, then the core crates | each shard's compile/link phase (160-390 s) is now the wall: the core shard links 141 test binaries and spends 245-386 s before its first test, against a 125-155 s run phase (nextest measurement, row 4); matklad reports a large compile-time cut from this on Cargo | medium; follow-up after W2-core (the W2 lanes are moving `goat2-host` test files) |
| 4 | cargo-nextest (tests from all binaries in parallel; optional build archive reused by shards) | measured, no gain on `ubuntu-latest` (lane `goat2_speed_ci_nextest`, 2026-12-04): run phase per shard incl. doc tests, nextest (branch runs 47231131777 / 47234189247) against cargo test (`goat2` run 47228941508): core 138/147 s vs 154, host-crates 71/75 vs 56, host-it-1 69/125 vs 72, host-it-2 99/64 vs 84, host-it-3 45/47 vs 82, host-lib (one binary) 87 vs 62; sum about equal (480/515 s vs 518 s). The 4-CPU runners are CPU-bound (sum of test times / 4 = wall in every shard), so overlapping binaries only removes idle tails, and nextest pays a process start per test. Aggregate `Rust` 9 min 42 s / 11 min 5 s against 8 min 15 s / 8 min 18 s, set by the core shard's compile | not adopted; revisit with larger runners (row 8). It surfaced tests with short wall-clock windows that fail under steady load: `goat2-host-assets` `browser_capture.rs:932` (real Chrome, 20 s), `goat2-host/tests/thread_actions.rs:1983` (300 ms snooze); and flaky tests that fail under cargo test too: `goat2-host-engines` `usage_ledger/service.rs:818` (15/100 module runs, 13/200 alone), `goat2-host/tests/acp_registry.rs:1572`, `:1835` |
| 5 | CI on lane branches before READY (a PR into `goat2`, so it can read `goat2`'s cache) | fewer red trains, desk stops waiting on CI | medium |
| 6 | A second desk for disjoint crates (Desk A keeps `goat2-host`, manifests and contracts) | up to 2x throughput when the queue is disjoint | low-medium |
| 7 | Change-based Rust test selection (changed crates + reverse deps, full run periodically) | small until `goat2-host` is split: every `goat2-host-*` change pulls in `goat2-host` | medium |
| 8 | Faster runners: self-hosted for `goat2` pushes only, or paid larger runners | large compile cut on warm self-hosted targets | medium; security review (public repo) or cost |
| 9 | cargo-hakari workspace-hack crate | 1.1-1.7x on scoped `-p` builds | medium; new crate |
| 10 | Shard the desk's long test stage across idle Macs on the exact candidate SHA: `lane-merge.sh --batch --shard local:2[,<ssh host>]` (`scripts/lib/shard_gate.py`, section 4.4). Each machine builds the test binaries itself (shard hosts in `~/Developer/goat2_shard`, starting while the desk compiles) and one queue hands binaries out, heaviest first | measured 2026-12-05 on macbookpro2 (15 cores, 48 GB). Train 31a candidate `88e7c90c8ef` (26 crates, 320 test binaries): test build 116-191 s, serial run 932 s (686 s inside the test harnesses), 1 slot 906 s, **2 slots 447 s**, 3 slots 429 s (CPU-bound: unit time 893 -> 1285 s), same 2 red binaries every time. Side by side on Desk B's train 32 (4 squashes, 9 crates, replayed on `cc0f9d54115`, dry run): serial round-1 gate 1042 s, `--shard local:2` 882 s, both GREEN; test run 687 s -> 373 s. Compile share of a round: about 6 min (fmt + check 43-73 s, cheap stage 1-2 min, clippy 76-127 s, test build 2-3 min). Build once and copy was rejected: 308 test binaries are 29.5 GB, and a 7.7 GB sample took 433 s to mac-studio and 386 s to macmini (18-20 MB/s), so 25-28 min per host against a 10-180 s warm build. No nextest on any machine (toolchain installs are owner-only), so the tool runs the binaries itself with cargo's own arguments and environment (a recording runner). Linux machines are refused (`cfg(target_os)` changes the test set). | done for Desk A with `local:2` (expected round about 15 min: 6 min compile share plus about 7.5 min run, against 35-60 min); Desk B adds `jun@macbookpro2`. Open: mac-studio's ssh key is not authorized on macbookpro2 or macmini (owner adds it, then Desk A adds `jun@macbookpro2`); macmini is too small (about 60 GB free) to be a shard host |

## 8. Research notes (public sources)

- **Batching and queues.** GitHub merge queue: min/max group size 1-100, a wait time, and a failed entry is removed and
  the entries behind it rebuilt without it; workflows must trigger on `merge_group`
  ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)).
  bors-ng splits a failed batch in two, O(E log N) builds against O(N) one by one
  ([bors-ng](https://github.com/bors-ng/bors-ng)). Rust rolls up small PRs because CI takes ~3 h, bisects a failed
  rollup by hand and drops the culprit; `rollup=never` for changes "we would likely want to bisect to"
  ([rollups](https://forge.rust-lang.org/release/rollups.html), [reviews](https://forge.rust-lang.org/compiler/reviews.html)).
  Zuul tests changes speculatively in parallel and drops a failing one, retesting those behind it
  ([gating](https://zuul-ci.org/docs/zuul/latest/gating.html)). Uber SubmitQueue: 5% conflict chance with 2 concurrent
  changes, 40% with 16; large batches fail and split often
  ([paper](https://dl.acm.org/doi/10.1145/3302424.3303970)). Chromium's CQ tests each change alone and reuses a passing
  dry run ([cq.md](https://chromium.googlesource.com/chromium/src/+/main/docs/infra/cq.md)).
- **Batch size and bisect.** Trunk halves a failed batch, suggests starting at 4 and keeping batch failures under 10%
  ([Trunk](https://docs.trunk.io/merge-queue/optimizations/batching)); Mergify documents multi-way splits
  ([Mergify](https://docs.mergify.com/merge-queue/batches/failures/)).
- **Tests.** nextest: 1.37-3.38x faster than `cargo test` ([benchmarks](https://nexte.st/docs/benchmarks/));
  `count:` partitioning is deprecated for `slice:`/`hash:` ([partitioning](https://nexte.st/docs/ci-features/partitioning/));
  build once, run elsewhere ([archiving](https://nexte.st/docs/ci-features/archiving/)). One integration test binary
  instead of many ([matklad](https://matklad.github.io/2021/02/27/delete-cargo-integration-tests.html)).
- **Caching.** Swatinem/rust-cache keeps dependencies only, not workspace crates
  ([rust-cache](https://github.com/Swatinem/rust-cache)). A run restores caches from its own branch, the default branch
  (`dev` here) or a PR's base, not from sibling branches
  ([caching](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)). sccache cannot
  cache linked or incremental crates ([sccache](https://github.com/mozilla/sccache)). kache shares compiler outputs
  across worktrees copy-on-write and has a CI action ([kache](https://github.com/kunobi-ninja/kache)).
- **Selection.** determinator maps changed files to affected packages and recommends periodic full runs
  ([determinator](https://docs.rs/determinator/latest/determinator/)); cargo-hakari stops feature unification from
  rebuilding on `-p` subsets ([hakari](https://docs.rs/cargo-hakari/latest/cargo_hakari/about/index.html)).
- **CI plumbing.** One running + one pending run per concurrency group; `cancel-in-progress` cancels the running one
  ([concurrency](https://docs.github.com/en/actions/writing-workflows/choosing-what-your-workflow-does/control-the-concurrency-of-workflows-and-jobs)).
  Public repos get 4 CPU / 16 GB `ubuntu-latest`
  ([runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)); GitHub recommends
  self-hosted runners only for private repositories
  ([self-hosted](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/add-runners)).
