# OpenCodex recognition in the fleet updater: ocx-child and the stale Desktop runtime

## Goal
Make GOAT 2's fleet updater recognize OpenCodex Remote Link's planted `ocx-child` (cc-01/03/04/05 had no OpenCodex row at all) and stop dead-ending an OpenCodex Desktop whose `ocx update --desktop --check --json` exits 2 (`old-runtime-serving`) where `ocx update --desktop --json` can finish the replacement.

## Baseline & Audit Evidence
Baseline `origin/goat2` `d8db35474e7`. OpenCodex contract read at `origin/dev` `fd8028a455`.

- Read: `native/ocx-child/src/cli.rs` `run_cli` prints `opencodex <OCX_PROTOCOL_COMPAT_VERSION>` (`native/ocx-child/src/lib.rs`, 2.98.0) for `--version`; `cmd_status` prints `runtimeRole`, `proxy.running`, `listen.port`.
- Read: `src/link/remote-plant.ts` and `src/link/remote-windows.ts` put it in `~/.local/bin` (hand-placed), `~/.cache/opencodex/bin` (planted), PATH; Windows `%USERPROFILE%\\.local\\bin`, `%USERPROFILE%\\.cache\\opencodex\\bin`, `%LOCALAPPDATA%\\opencodex\\bin`.
- Read: `src/desktop-update/headless.ts` not-newer branch: a check always reports a stale runtime as exit 2; an apply restarts it only for path style windows with runtime handoff `restart` (MSI applier) and reports `runtime-replaced`; macOS and the Linux deb report it again with `restartAdvice()`.
- Observed before the fix: the Windows exit-2 row was refused, and its installed version equal to the feed would read as `up_to_date` and `AlreadyCurrent`.

## Decisions
- `ocx-child` is a new `InstallKind::OpenCodexLinkChild`: refused (its Home plants and replaces it), no feed lookup (its version is a protocol), role Child while attached, a row only when no full OpenCodex install exists.
- Exit 2 is promoted to `OpenCodexDesktopHeadless` only for `platform: windows` with a serving runtime older than the installed version; the row's current version is the serving one. POSIX stays refused with OpenCodex's own advice.
- An apply of a checked headless offer refuses when the recheck no longer confirms it (review round 1 P1).
- Fix forward: the probe's `--version` calls (every runtime, pre-existing) have no per-command bound.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_opencodex_child_recognition` | OpenCodex recognition thread | this change, base `d8db35474e7` | tip in the PR (2026-12-10) |

## Verification
- Red first: the 7 new probe/classify/fleet tests failed before the implementation; `a_windows_stale_runtime_offer_needs_its_check_again_at_apply` failed without the apply recheck.
- `cargo test -p goat2-host-service`: 617 passed, 0 failed, 1 ignored. `cargo clippy -p goat2-host-service --tests -- -D warnings`, `cargo fmt --all --check`, `cargo check --workspace --all-targets --locked`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`: clean.
- Review (Codex gpt-6.1-terra xhigh): round 1 FAIL (P1 apply recheck, P2 unbounded status), round 2 PASS; the status watchdog then escalated to KILL.

NOT RUN: a Windows build or clippy of the crate (no Windows target on the build machine); a live run against cc-01/03/04/05 and a real Windows OpenCodex Desktop.

