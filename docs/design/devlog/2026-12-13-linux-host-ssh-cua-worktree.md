# Linux host bundle: SSH add-machine health port, Computer Use readiness, git 2.34 worktree list

## Goal

Three Linux E2E bugs fixed on `goat2` with RED->GREEN regression tests, in one Fast-CI-only Ready PR:
#5677 (Add a machine over SSH times out after a healthy install), #5679 (Computer Use Settings says Ready while
AT-SPI needs action), #5650 (`git worktree list -z` fails on git 2.34).

## Baseline & Audit Evidence

Baseline `6561eb7f60` (origin/goat2, 2026-12-13). Observed by reading code at that commit:

- #5677: `crates/goat2-host-service/src/ssh/host_prepare/checks.rs:230` fills an unset port with
  `DEFAULT_PORT` (3773); `host_prepare/remote.rs` `build_probe_command` and `build_health_check_command` curl
  `127.0.0.1:<port>/health`; `crates/goat2-host-service/src/config.rs:272` binds port 0 when no `--port` is given,
  and the service units pass none by default. `goat2-host status --data-dir`
  (`crates/goat2-host-service/src/host_process.rs:858`) answers `running: true` only when the server named in
  host.json answers /health with its own pid and instance, and its `version` is the running binary's.
  The fleet join (`crates/goat2-host-core/src/ssh_connect.rs:46`) admits through Pen after a healthy prepare and
  never uses the port again.
- #5679: `packages/goat2-client/src/computerUseViewModel.ts` `deriveReadinessKind`/`deriveHealth`/
  `deriveStatusSummary` read only `permissions.state`; `linuxSession` feeds only the checklist rows. The source
  badge reads helperSource/grantee (macOS identities) and ignores `driverState`. `ComputerUseSettingsPage.tsx`
  uses `helper.finderNoPath`/`finderNoBridge` on every platform. Reported capture: issue #5679.
- #5650: `crates/goat2-host-worktree/src/worktree/list.rs:86` and `inventory_core.rs:387,421,563,621` run
  `worktree list --porcelain -z` with no fallback; `-z` arrived in git 2.36. `goat2-host-forge`
  (`git_actions/branches.rs:196`) and `goat2-host-mesh` (`vcs_refs.rs:496`) already fall back to the line form.

## Decisions

- #5677: keep an unset port unset; on POSIX use the launcher's `status --data-dir` for probe and health wait
  (keyed on host.json pid+instance, so a 200 from another server cannot pass). Explicit port: unchanged curl.
  Windows: unchanged (3773), as the issue asks. No host-core change.
- #5650: fall back only on git's usage exit 129 (unknown `-z`), so a non-repository (128) costs no second spawn.
  Line-form paths are taken verbatim: git < 2.36 never C-quotes them.
- A-gate (gpt-6.1-terra xhigh, two rounds): round 1 found that git 2.34's line form prints paths raw, so a
  line break in a path can forge records. The fallback fails closed instead: observed with git 2.34.1 that the main
  record's path is the real common dir without "/.git" (also with `--separate-git-dir` or a `core.worktree` holding
  a line break) and that lock reasons are C-quoted; every record must be the main worktree or a distinct registered
  `worktrees/<id>/gitdir` path, every line a known field, with up to three attempts before refusing.
- The SSH status reading parses `goat2-host status`'s JSON in Rust and keeps only `running`, `version` and
  `reason`; the not-ready error never carries the record's pid, port or data folder.
- Fast CI only, no `ci:*` opt-in labels: the owner's brief for this lane (2026-12-13) says so explicitly; the
  equivalent suites ran locally (below).
- #5677 already-ready with no port (C-gate opus P2, kept as a decision): a healthy host found behind the data
  folder is admitted as it runs, without reinstalling, the rule an explicit-port host always had; the fleet join's
  feed tag is resolved only when it installs. Before this change such a host was reinstalled only because the 3773
  probe could not see it. Upgrading members stays the fleet updater's job.
- #5679: `readinessKind` stays `ready` (enablement and wire unchanged); a separate `linuxGaps` flag drives the
  pill and summary. `waiting` is not a gap (Wayland portals ask on first use).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/d5be6414 | this lane | #5677 #5679 #5650 | f3fd38c061 (#5650), 38437cb64a (#5677), 09348d360a (#5679), then test, review-fold and devlog commits; pushed as `goat2_linux_host_bundle_5677_5679_5650` (2026-12-13) |

## Verification Proofs

On `ad354e1245`/`a62fd80eff` (Linux x86_64, Ubuntu 24.04, git 2.43; git 2.34.1 from the Ubuntu 22.04 package,
extracted to a scratch folder and passed in through a wrapper):

- RED on the base sources, GREEN after:
  - #5650 `cargo test -p goat2-host-worktree --lib list_legacy`: base 3 failed (exit 129 "unknown switch `z'"),
    same with `GOAT2_TEST_LEGACY_GIT` = git 2.34.1; after: 9 passed with the fake git and with git 2.34.1.
  - #5650 `cargo test -p goat2-host --test phone_ws phone_workspace_rebind_requires_known_sibling` with git 2.34.1
    first on PATH: base worktree sources failed ("cannot list repository worktrees", the reported symptom); passed after the fix.
  - #5677 `cargo test -p goat2-host-service --lib ssh::host_prepare::install_check_tests`: base 3 of the new tests
    failed (health curled 3773; probe missed the running host; error without the status reason); after: 10 passed, 3/3 runs.
  - #5679 `vitest run src/computerUseViewModel.test.ts` (client): base 3 failed ("health.ready" for a Linux gap);
    `vitest run src/settings/ComputerUseSettingsPage.readiness.test.tsx` (web): base 1 failed ("Helper not detected …
    Ready"); after: 15 and 6 passed.
- Suites: `cargo test -p goat2-host-service` 675 passed; `cargo test -p goat2-host-worktree` 274 passed;
  `cargo test -p goat2-host-forge` 886 passed; `cargo check -p goat2-host-core -p goat2-host-mcp-dispatch --all-targets`
  clean; `cargo clippy -p goat2-host-service -p goat2-host-worktree --all-targets -- -D warnings` clean;
  `cargo fmt --all --check` exit 0.
- `pnpm -r typecheck`; `@goat2/client` `pnpm test` 2178 passed; web `vitest run src/settings/ComputerUse
  src/host/computerUseViewModel.test.ts src/i18n` 147 passed; Playwright `e2e/computer-use-input-guards.spec.ts` 2 passed.
- `pnpm check:ratchets` exit 0 (`host-core-src-lines` unchanged: no host-core file touched); `pnpm check:i18n` 9
  languages, 0 problems; `pnpm check:frontend --changed origin/goat2` ok; `node scripts/check-discipline.ts origin/goat2`
  0 findings; `pnpm check:parity` 0 findings.
- UI evidence: Settings > Computer use on a Linux desktop with the driver ready and AT-SPI needing action, before
  and after (uploaded to `pr-assets`, linked from the PR).

- Dual C-gate on `352820a8b9` (read-only): claude-opus-5-5 xhigh PASS, grok-4.7 xhigh PASS, 0 P0/P1. Folded after:
  git < 2.31 refused with "git 2.31 or newer is needed" (new test), status-mode wording ("does not report the version
  it runs", "did not report a running host"), the no-bridge hint per platform, and a driver version never overriding
  the host's `driverState` (new assertions). The final-head receipts are in the PR description.

NOT RUN: a live Add a machine over SSH against an Ubuntu 22.04 VM (no VM on this machine; the scratch-HOME shell
tests run the real probe, install and health scripts); Windows and macOS runs; `ci:*` opt-in CI jobs (owner brief).

## Open Gaps

1. Windows SSH health still asks 127.0.0.1:3773, as #5677 asked to keep it; whether a Windows service host started
   without `--port` binds an ephemeral port is unverified. Next: check `service/windows` for the port it passes.
2. git before 2.31 has no `rev-parse --path-format`, so the line form is refused there (listing fails as before);
   Git for Windows before 2.36 is refused too (the main-path check uses "/.git"). Both are below the supported floor.
3. `ssh::host_prepare::upgrade_tests::pen_route_closing_during_activation_waits_for_the_new_version` failed once in
   the first run right after a cold build (suite took 8 s instead of 2 s) and passed in the next 8 runs; its activation
   and health path is untouched here. Next: check whether its 5 s poll is too short under load.
4. The Linux card still titles its diagnostic box "Helper diagnostic" (not part of #5679).
5. On git before 2.36 every listing starts three git processes (the refused `-z`, the line form, `rev-parse`); a
   per-`Git` "no `-z`" cache would save one (C-gate opus P3, follow-up).
6. `goat2-host-mesh` `vcs_refs.rs` (and `goat2-host-forge` `git_actions/branches.rs`) already fell back to the line form
   before this change, without the registered-path acceptance check added here; they only read branch-to-path pairs.
   Next: route them through `list_worktrees` (C-gate grok P3).
7. The upgrade tests answer the health step with scripted `HTTP_STATUS=200` output, so they do not pin which health
   command an unset port uses; the scratch-HOME tests and `wait_for_remote_health` test cover it (C-gate P3).
