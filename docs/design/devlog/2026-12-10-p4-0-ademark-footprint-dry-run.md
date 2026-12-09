# 2026-12-10 Part 4 P4-0 follow-up: ademark footprint metrics, dry run and CI

Lane: P4-0 cold-start harness and build-info hostVersion. Base: `origin/goat2` at `d0ae3f4e67`. Class: C1 (bench and
CI tooling only; no product code).

## Audit of what had landed

- `build-info.json` `hostVersion` is complete on the base (#4689): `apps/desktop/scripts/write-build-info.ts` is the one
  writer, `scripts/build-dev-app.sh` and `scripts/release/package-platform-release.ts` both call it, the release workflow
  passes the tag, and `apps/desktop/src/app/readBuildInfo.ts` / `shippedHostVersion.ts` read it. Nothing to add.
- `scripts/bench/ademark/` had the strict schema, the diff and `run.ts` (preflight, host-boot H1/H2, diff), as recorded
  in `2026-12-09-p4-w0-ademark-build-info.md`.
- Missing: host-boot measured time only (no RSS, no child count); no test ever booted a host, so the spawn, /health,
  stop and cleanup path had no automated check; and no CI job ran the ademark or write-build-info tests.

## Changes

- `footprint.ts`: process-tree RSS and descendants of the host from `ps -A -o pid=,ppid=,rss=` (numbers only, never
  command lines). Pure `parseProcessTable` / `treeFootprint` plus a live reader; Windows returns null for now.
- `schema.ts`: report-only metrics `H3_host_rss_mb` and `H4_host_children` (schema version stays 1: the metric table is
  the registry, and both are additive and ungated).
- `run.ts`: host-boot reads H3/H4 after `/health` 200 and `--settle-ms` (default 1000), records them only when every
  sample has one, and takes a launch command so `--dry-run` can boot `fake-host.ts`. A dry run records the all-zero
  commit and `official: false` and refuses `--official`, `--merge`, `--drop-caches`, `--sha`, `--host-binary`, `--engine`.
- `fake-host.ts`: stand-in host with the start line, `/health`, one helper process and the stdin stop; it waits for its
  helper before leaving, so the test can prove no process outlives a run.
- `.github/workflows/ci.yml` Repo Hygiene: `node --test scripts/bench/ademark/*.test.ts apps/desktop/scripts/write-build-info.test.ts`
  (Node built-ins only, no install).

## Verification

- `node --test scripts/bench/ademark/*.test.ts apps/desktop/scripts/write-build-info.test.ts`: 40 pass, 0 fail.
- Red first by mutation: dropping grandchildren from `treeFootprint` failed the footprint test; recording H3 from
  partial samples failed 2 host-boot tests. Files restored after each.
- `node scripts/bench/ademark/run.ts --mode host-boot --dry-run --runs 2` on the lane Mac: H1 ~46 ms, H2 ~54 ms,
  H3 ~112 MB, H4 1 (fake host numbers, not a baseline).

NOT RUN: a host-boot against a real goat2-host build and an official clean-machine baseline (needs a dedicated
machine per the README). NOT RUN: H3/H4 on Windows (no reading implemented; runs there carry H1/H2 only).

## Review (Codex gpt-6.1-terra xhigh, read-only, round 1 on `30f63b3237`)

- A-Gate PASS (no P0/P1). C-Gate FAIL with one P1, fixed: a dry-run file was accepted as a diff baseline, and
  against a real run its absent gated metrics read as `new` (a pass). The all-zero commit is now reserved
  (`DRY_RUN_SHA` in `schema.ts`); `diffRuns` refuses one dry run on either side under any flags, and two dry runs
  without `--allow-dry-run`. Red first by mutation: removing the one-dry-run refusal failed the new diff test.
- P2 fixed: a host exiting while `ps` ran could drop H3/H4 silently. `ps` now also reads the process state, an
  exited (zombie) root has no footprint, and `bootOnce` fails the sample on macOS and Linux when the tree cannot be
  read or the host exited by then.
- P2 fixed: `--merge` kept an older file's H3/H4 when the new run had none; it now replaces H1 to H4 as one set
  (red first: the old spread failed the new merge test).
- P2 documented: H3/H4 joined schema version 1, so readers from before them refuse such files (README note).
- P2 answered, no change: the fake-host test bounds bootOnce with a 30 s safety timeout around a boot of about
  50 ms and asserts no deadline behaviour, so the fake-child rule's start-then-arm order and 50-run load proof do
  not apply. The ESRCH check is sound in the passing path: this process reaps the host before `bootOnce` returns, and
  `fake-host.ts` reaps its helper before it exits; reuse of those pids within milliseconds would need pid wraparound.
- P3 left open: `bootOnce` now takes a `HostCommand` and `BootSample` has more fields (no other callers in the
  repository); killing the process group after its leader was reaped is inherited from the base.

