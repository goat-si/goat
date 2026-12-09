# 2026-12-09 Part 4 Wave 0: build-info hostVersion and the ademark bench harness

Lane: `goat2_part4_w0_ademark_harness_and_build_info`. Base: `origin/goat2` at `2f6f6a79e6ac`. Class: C3 (a packaging
contract shared by the macOS and Linux/Windows packagers, plus a new script folder).

## Goal

1. Every packaged desktop app carries `build-info.json` with `hostVersion`: the version its bundled goat2-host
   reports, checked against that binary, so Wave 1 (P4-A) can compare it with a running host. `apps/desktop/src/main.ts`
   is not changed here.
2. A zero-dependency harness under `scripts/bench/ademark/` that checks a machine is clean, times goat2-host cold
   boot and diffs a before/after commit pair against the Part 4 budgets.

## Baseline (read from code at `2f6f6a79e6ac`)

- Two producers wrote `build-info.json` by hand: `scripts/build-dev-app.sh` (a heredoc) and
  `scripts/release/package-platform-release.ts` (Linux, Windows). `readBuildInfo` in `apps/desktop/src/main.ts`
  reads the file; it does not read `hostVersion` yet (P4-A does, in Wave 1).
- goat2-host prints `{"version": ...}` for `goat2-host version`. The version is `GOAT2_BUILD_VERSION` when set
  (the release tag) and otherwise `<crate version>+<sha12>` (`crates/goat2-host/src/server.rs` `version()`).
- Release Linux/Windows hosts are cross-compiled with `GOAT2_BUILD_VERSION="$TAG"`
  (`.github/workflows/goat2-release.yml`), so the packager cannot run them.

## Decisions

- One writer, `apps/desktop/scripts/write-build-info.ts`, used by both packagers. It keeps the existing field order and
  adds `hostVersion` last. Verification: `exec` runs `goat2-host version` with only `PATH` in its environment and
  requires the expected value. `scan` is for cross-compiled binaries: it requires the stamp
  (`GOAT2_BUILD_VERSION`, or the full commit when unset) inside the binary bytes. Any mismatch stops the build.
- `package-platform-release.ts` takes `--build-version` (required for the desktop package, not for `--host-only`);
  the release workflow passes `$TAG`. The shared release test fixture now stamps its fake goat2-host.
- `build-dev-app.sh` keeps writing the old fields when it builds an older commit that has no writer, as it does for
  other scripts such commits predate, and says that `hostVersion` is not recorded.
- ademark: strict schema 1 (unknown keys and metrics refused, values must be sample medians), gates A1 +5%, A5 +30 MB,
  A6 +0.15 percentage points, budgets B1_sidecall_tokens 0 and A9 0, a gated metric missing after counts as a failure, and runs from
  different machines are refused. H1/H2 time the host start line and `/health` 200 as `hostSupervisor.ts` waits for them.

## Verification (observed on the lane machine)

- `node --test apps/desktop/scripts/write-build-info.test.ts scripts/bench/ademark/*.test.ts`: 34 pass, 0 fail.
- Red first: breaking the sha12 rule or the byte scan in the writer failed 3 tests each; breaking the relative gate,
  the budget or the missing rule in `diff.ts` failed 2, 1 and 1 tests.
- `node --test scripts/release/package-mac-release.test.ts scripts/release/cua-artifacts.test.ts`: 19 pass (new:
  `build-info.json` holds `hostVersion`, refusal without `--build-version` and with a stamp the host lacks).
- Real binary: a released nightly goat2-host gave `hostVersion` equal to its tag in both `exec` and `scan`
  modes; a wrong tag exited 1 in both. `--mode host-boot --runs 3 --engine fake`: start line ~185 ms, `/health` ~186 ms,
  no host or scratch folder left behind. `--mode preflight` reported the lane laptop NOT ready (swap in use,
  0.18 cores busy), as expected for a machine in daily use.

NOT RUN: a full `scripts/build-dev-app.sh` build (heavy release cargo build on this laptop); the release workflow
change runs at the next release. NOT RUN: an official clean-machine baseline (needs a dedicated machine per the README).

## Review (Grok 4.7, read-only, round 1)

- P1 fixed: the release workflow passes `--build-version` only when the checked-out packager knows it, so a
  `workflow_dispatch` of an older SHA still packages.
- P2 fixed: `host-boot` sets `GOAT2_SHELL_ENV=desktop` and `GOAT2_HOST_OWNER=app` like the app, `--official` defaults
  to the fake engine, the host runs in its own process group and is killed with it, stdin EPIPE is ignored, Windows
  keeps `SYSTEMROOT`/`COMSPEC`/`PATHEXT`/`TEMP`, and free disk is counted in decimal GB like `disk-preflight.sh`.
- P3 left open: `hostVersion` is not read until P4-A; the scan is a substring match (release verification still runs
  `goat2-host version` on the target runner); a gated metric measured only after is reported as `new`.
