# Lane goat2_p0_cua_privacy

Thread `thr_e9421eb151e74b73b26ca0594b901f90` (macmini). Base `origin/goat2` `18f04601874`. Class C4 (computer use,
permissions): full review. Scope: `goat2-host-cua` desktop/*, `permissions.rs`, `audit_log*`, `goat2-host-screen`,
`goat2-host-speech`, `apps/desktop`. Out of scope: `cua/driver.rs` spawn/socket sites (goat2_spawn_cloexec), apps/web bot files.

Rule per row: prove the defect on GOAT 2 with a failing test, or record N/A with file:line evidence. Every fix is red-first.

## Rows and verdicts

| Row | Source | GOAT 2 finding | Slice | Verdict |
|---|---|---|---|---|
| P0-01.1 TCC grant inheritance | v1 #1208 | Electron starts the host with a plain `spawn` (`apps/desktop/src/hostSupervisor.ts:879`); only the computer use helper disclaims (`apps/desktop/native/computer-use-helper/main.swift:278`). Host, provider CLIs and shells take GOAT 2.app as their responsible process. | S5 | **DEFECT confirmed, not fixed: the owner withdrew the decision without choosing (2026-12-05, recorded as no)**. No code change; GOAT 1 interim disclosure stays (`NSMicrophoneUsageDescription`, `scripts/build-dev-app.sh:883`). A fix needs a new owner request. |
| P0-01.2 Desktop Preview Stop/Private race | v1 #1303 | Defect on GOAT 2: a host Stop never reached the desktop. `PendingGuard` only dropped the host waiter (`crates/goat2-host-screen/src/screen/relay.rs:435`), and the desktop served the request to its deadline, so `type_text` could insert after its awaited snapshot, lease and click (`apps/desktop/src/screen/ScreenTabOps.ts:477-490`, only a deadline check at `:257`). Private part N/A: GOAT 2 has no private mode for agent preview tabs ("private" exists only in recording redaction, `apps/desktop/src/preview/Manager.ts:416`), and a person's takeover is refused on every CDP send (`AutomationPorts.ts` admitLeaseCall); R2 confirmed. Fix: contract-first `HostFrame::ScreenTabCancel` (`9df81d3be4d`), then host sends one cancel for a written request whose waiter dropped; the desktop treats a cancelled request's deadline as passed in ScreenRelay and in the automation port (`relayDeadlinePassed`), re-checked after awaited document reads; a dropped host connection cancels what is still served. Residual (as in GOAT 1): an effect already handed to the renderer or inside a CDP call finishes and the host reports unknown. | S3 | **FIXED red-first, LANDED goat2 `ce66008d8d5`** (contract + host + desktop, one squash, Desk A train 25); contract APPROVE @ `d5b5adf1750`; R1 CHANGES -> fixed; R2 CHANGES (1 P1 same class + 2 P2) -> fixed red-first in `eccaae34e55`, no third round |
| P0-01.3 microphone identity | v1 #2008 | GOAT 2.app is signed with `audio-input` (`apps/desktop/resources/entitlements.mac.plist:11`); the renderer records (`apps/web/src/v1/seam/goat2/composer/ComposerVoiceControl.tsx:86`), the host only relays PCM. Same inheritance path as P0-01.1. | S5 | **DEFECT confirmed, not fixed: the owner withdrew the decision without choosing (2026-12-05, recorded as no)**. No code change; GOAT 1 interim disclosure stays (`NSMicrophoneUsageDescription`, `scripts/build-dev-app.sh:883`). A fix needs a new owner request. |
| P0-01.7 selectText browser guard | v1 #3935 | GOAT 2 had no browser surface guard at all: `browser_surface_required` existed in contracts (`crates/goat2-contracts/src/screen.rs:69`) but nothing produced it, so `select_text`, click, typing and drag on a browser's web content reached the driver (red: 5 of 7 new engine-path tests failed before the change). Fix `4525a81e7bc`: v1 `BrowserAppSurfaceGuard.ts` ported with `select_text` guarded (`crates/goat2-host-cua/src/cua/desktop/browser_surface.rs`), wired before every guarded driver send (`engine.rs` input path and `select_text`). Divergences: static messages without app name or detail; browser inputs inside a cell group refused outright (no host group preflight). | S2 | **FIXED red-first, LANDED goat2 `99e1ed3ffeb`** (terra xhigh R1 APPROVE @ `4525a81e7bc`); P2s fixed forward red-first in `6d7eb1f9801`, LANDED goat2 `69725d60164` (mixed element+coordinate targets refused; focus, filtered, degraded and incomplete-read tests), branch `goat2_p0_cua_privacy_s2b`. **Superseded 2027-01-01:** the owner approved `screen.app()` input in browser windows and the guard was removed ([devlog](../design/devlog/2027-01-01-cua-allow-browser.md)) |
| P1-03.6 item 3 approvals, arbitration, private fields | v1 #3720 (14 items) | Per-item table below. GOAT 2 matches what GOAT 1 shipped; the open items are features GOAT 1 never built either. | S4 | **N/A at parity; open items are OPEN-V1 (table)** |
| Backlog P1 CUA audit-log gate failure | `docs/backlog/P1.md:14` | The gate failure on `d7475dfdb47` (2026-12-03) was a lock inherited by a child another test forked while the writer held it; `720c475ffe6` (2026-12-04, goat2_gate_flakes) made the reopen wait out that lock (`crates/goat2-host-cua/src/cua/audit_log_tests.rs:82`, `audit_lock.rs:6`). Fresh proof on `b6684643253`, macmini, 10 busy loops + `RUST_TEST_THREADS=4`, 2 parallel copies: `cua::audit_log` 100/100 green, full `goat2-host-cua` lib 10/10 green (424 passed each) at load 31. | S1 | **N/A: already fixed on GOAT 2** (no code change; the backlog entry can be removed by its owner) |

## Slices

- S1 audit-log flake: reproduce under load, find the cause, red-first fix or N/A with a 50x proof.
- S2 browser surface guard: port v1 `apps/server/src/screenCode/BrowserAppSurfaceGuard.ts` (origin/dev, with #3935's
  `select_text`) into the `goat2-host-cua` input path, red-first on web content, address bar and select_text.
- S3 preview relay: check GOAT 2's guest input path for the v1 focus-probe window; generation fence checked
  synchronously before `insertText` / `sendInputEvent`.
- S4 #3720 audit: one verdict per item (present, defect fixed, or open because GOAT 1 never built it).
- S5 TCC disclaim: start the host with responsibility disclaimed so neither it nor its children inherit GOAT 2.app's
  grants; needs an owner decision on the default (see Decisions).

## #3720 items (P1-03.6 item 3)

OPEN-V1 = GOAT 1 never built it either (feature work beyond parity, not a regression); verdicts read at `b6684643253` against GOAT 1 `origin/dev` `905c3e48af9`.

| Item | Requirement | Verdict | GOAT 2 evidence | GOAT 1 evidence |
|---|---|---|---|---|
| #1219 | one-window approval, Space epoch, host-wide Always allow list | OPEN-V1 | approvals keyed by thread/run/app (`crates/goat2-host-cua/src/cua/approvals.rs:58-107`), per-thread Always allow survives restart (`:210`) | issue text: v1 grants app-wide, no window scope or host list |
| #1235 | secure-field detection, pause, capture refusal; human vs agent input | OPEN-V1 (secure-field pause off in both); capture defence present | helper private mode off by default (`apps/desktop/native/computer-use-helper/HelperSafety.swift:21-29`); screenshots refused under secure event input (`engine.rs:985-1015`); human input does not pause admitted work by owner policy (`engine.rs:237-246`) | `HelperSafety.swift:20-22` hard-disabled; `agentInputLog.ts:113-117` human input never pauses |
| #1237 | stale element refs, mixed targets, contradictory refusals, private observations | PRESENT at parity | refs are per observation and stale refs refused (`desktop/observations.rs:215-230`, `desktop/input_plan.rs:675-686`); a reply has one `Effect`, so "refused but maybe sent" cannot be expressed; driver `effect: refused` maps to not sent (`engine.rs:5724`) exactly as v1 | v1 `DesktopTargetHost.test.ts` "preserves the driver's %s outcome": refused -> possibleCommit false |
| #1336 | fence the first browser recording frame against Stop/private | OUT-OF-SCOPE (apps/web recording compositor, lane F); candidate flagged | desktop emits private only on change (`apps/desktop/src/preview/RecordingRedaction.ts:178-184`); web subscribes after capture starts (`apps/web/src/v1/browser/browserRecording.ts:629-643`); unproven whether the store replays the current state | v1 `ServerBrowser.ts:1342-1359` seeds the first frame unfenced |
| #1480 | driver-side focus ownership check | OUT-OF-SCOPE (external cua-driver) | GOAT 2 Stop/release never restore focus | v1 #1473 accepted the native exception |
| #1488 | per-keystroke physical key reports | OPEN-V1 | keyboard polled, pointer tapped (`HumanInput.swift:62-65`, `:208-234`) | same polling, v1 `HumanInput.swift:178` |
| #1671 | FIFO waiters with deadline/cancel, UI | OPEN-V1 | immediate `app_busy` (`engine.rs:4969-4982`, `leases.rs:226-260`) | `ComputerUseAppLeases.ts:1-5`, `:133-155` immediate busy |
| #1695 | re-enable private mode, scoped unknown focus | OPEN-V1 | `HelperSafety.swift:21-29`, `:63-70` | `HelperSafety.swift:20-22`, `:41-47` |
| #1696 | fail closed when AX subrole lookup fails | OPEN-V1 (only matters once private mode is on) | `main.swift:917-923` | `main.swift:840-845` |
| #2139 | person-confirmed one-use send in Enter-to-send chat apps | OPEN-V1 | agent-supplied `send: true` (`desktop/guards.rs:515-550`) | `DesktopInputGuards.ts:513-546` same |
| #2347 | process-instance identity against PID reuse | OPEN-V1 | binding validated by pid/window (`engine.rs:3376-3406`) | `ComputerUseScope.ts:258-297` documents the same gap |
| #1214 | helper cursor/highlight hide on takeover/privacy, Escape, alignment | PRESENT (macOS); other OS qualification open | hide reasons and takeover hide (`cua/overlay.rs:554-562`, `:824-831`, `overlay_tests.rs:788`) | v1 helper overlay |
| #1505 | physical Escape stop, optional Input Monitoring | PRESENT (code); signed-helper hardware run NOT RUN | `HumanInput.swift:30-36`, `:130-144` | v1 #2374 |
| #1134 leftover | secure-field auto-pause off; approvals span more than one window | OPEN-V1 (same as #1695 and #1219) | as above | as above |

## Decisions

- 2026-12-04, lane lead: the browser surface refusal uses three fixed messages without the app name and no `detail`, because `AppError` carries static text only (`crates/goat2-host-screen/src/screen/app_port.rs:211-232`) and `ScreenRunError` has no detail field; recorded in PROVENANCE as a divergence.
- 2026-12-05, owner: withdrew without answering (recorded as no) the TCC disclaim design decision `dec_72ee18d22c8713b95306b2948d7c7e3a`. Measured on macmini: a bare binary spawned with `responsibility_spawnattrs_setdisclaim` (normal spawn and `POSIX_SPAWN_SETEXEC`) hung in dyld before `main`.
- 2026-12-05, coordinator: contract-first `HostFrame::ScreenTabCancel` approved; host + desktop built on it.
- 2026-12-05, coordinator: the TCC default (P0-01.1/.3) is the owner's decision; no default in code until the owner answers.
- 2026-12-05, follow-up measurement for the TCC decision (macmini, no GOAT app installed): the dyld hang is not
  disclaim itself. The same probe spawned with `responsibility_spawnattrs_setdisclaim` runs normally when its
  executable is on the internal disk: the child is its own responsible process (`responsibility_get_pid_responsible_for_pid`
  returns its own pid) and exits. It hangs only when the executable is on an external volume (`/Volumes/GOAT2`): the
  now self-responsible process waits in dyld on the removable-volume TCC check, with no one to answer. GOAT 2.app and
  its host binary live in `/Applications`, so a disclaimed host starts; but it and its children would then meet
  removable-volume, Documents/Desktop/Downloads and Local Network checks under their own identity, which matters for
  projects on external disks (this Mac's worktrees are on `/Volumes/GOAT2`). Any default-on needs that checked on a
  Mac with GOAT 2.app installed.

