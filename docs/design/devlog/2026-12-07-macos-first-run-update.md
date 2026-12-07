# macOS first run and desktop updates (lane MF)

## Goal
The Devin first-run probe findings on macOS are each proven or disproven from source and artifacts, and the real ones are
fixed: no Input Monitoring prompt GOAT never asks for, no automatic desktop restart while the person uses the computer,
no focus taken by a relaunch, no notification state the page cannot read. Plan and verdicts:
[docs/design/macos-first-run-update.md](../macos-first-run-update.md).

## Baseline & Audit Evidence
- Baseline `64bde42aef` (`goat2`); later branches cut from `56e8b43092` (S2) and `1da163d250` (S3).
- Reported (coordinator, 2026-12-07): Devin probe on a fresh macOS 26.6.2 VM, Nightly 0.1.0-nightly.20261207.1 updated to
  .2 and .3; seven findings.
- Observed now: the published .1 and .3 DMGs (SHA-256 matches SHA256SUMS) pass `spctl` (open and exec), `stapler validate`,
  `codesign --verify --deep --strict` and `syspolicy_check distribution` on macOS 27.0.
- Observed now: none of the .1, .2, .3 tags contains #4135 (`git merge-base --is-ancestor 026f8a2d`).
- Observed now: scratch probe apps with their own bundle IDs on macOS 27.0. A pointer-only listen-only event tap makes
  WindowServer ask tccd for `kTCCServiceListenEvent`, `universalAccessAuthWarn` handles it and the record becomes
  "Denied (System Set)" (the prompt). Polling `CGEventSourceSecondsSinceLastEventType` (HID keyDown/flagsChanged, and
  combined session any-input) writes no record and calls no prompt agent.

## Decisions
- Finding 6: the CUA helper makes its human-input tap only with Input Monitoring granted and polls otherwise (S1).
- Findings 2 and 3: an automatic desktop install waits for 300 s of idle time, re-checks at the handoff, defers without
  an error, and on macOS relaunches in the background with `showInactive()` (S2).
- Finding 5: the UX lane (macbookpro2) handed it to this lane. The permissions page shows "Set in your computer's
  notification settings" instead of Electron's value (S3); a native read is backlog P2.
- Findings 1 and 4 recorded without code: no artifact defect found; #4135 covers new hc cores (two fallback cases in
  backlog P2). Finding 7 skipped. Computer use default recorded on issue #4146.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mac_firstrun_update` | lane MF | S1 + design doc + backlog (#4154) | landed `63e705c130` from head `ceb486cda1` (2026-12-07; Fast Rust waived: goat2 base red on the private agent-iphone git dependency since `271364186cf`) |
| `goat2_mac_firstrun_update_s2` | lane MF | S2 desktop updater (#4157) | landed `c6050454ad` from head `bc06a32c07` (2026-12-07) |
| `goat2_mac_firstrun_update_s3` | lane MF | S3 permissions page (#4160) | landed `4c18f97c42` from head `f8a48cf897` (2026-12-07) |

## Verification Proofs
- S1: `scripts/test-computer-use-helper.sh` 9/9 suites (HumanInputTests 19), red first; helper typecheck exit 0.
- S2: `apps/desktop` `pnpm test` 1087 pass, 0 fail, 4 cancelled (the same 4 cancel on untouched `origin/goat2`);
  red first for the presence, handoff, Windows re-check and background relaunch tests.
- S3: PermissionsPage + SettingsRouteContent vitest 25/25, i18n 49/49, web `tsc` clean, red first.
- Each PR: `pnpm check:ratchets` pass, `scripts/check-discipline.ts` 0 findings.
- Review: terra (gpt-6.1-terra, xhigh) plan round 1 CHANGES (taken or answered); code round 2: #4154 and #4160
  APPROVE, #4157 CHANGES (one Windows P1) fixed in `bc06a32c07`.
- NOT RUN: a clean macOS 26 install for finding 1; a signed helper build live for S1; a signed Nightly updated end to end
  (real `open -g`, `showInactive()`); a Windows run of the Windows re-check test; a GOAT 1 comparison (`origin/dev` not
  reachable from the worktree).

## Open Gaps
- P2: native macOS notification-state read (backlog "Notification permission state on macOS").
- P2: hc cores that still start from the bundle (off-disk data dir, failed copy).
- P2: physical and synthetic input interleaved on a signed helper without Input Monitoring (S1 polling limits).
- Finding 1: retry on a clean macOS 26 install with the download tool's quarantine flag.
