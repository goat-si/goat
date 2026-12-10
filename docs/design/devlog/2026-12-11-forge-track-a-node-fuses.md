# Forge Track A: standalone Node and Electron fuses

## Goal and baseline

On baseline `bba00f340e64a3df6f6c3089b3cd5b5d5b8151f1`, package the standalone Node runtime for all desktop helpers and disable Electron's RunAsNode fuse. No Rust changes are in this lane.

## Decisions and review

The coordinator approved raising the macOS desktop minimum to 13.5 for the pinned Node 26.12.1. Independent Opus high review of `efa5106326ad59e556d75dcf625a1c064e666472` confirmed the Windows smoke and macOS ABI blockers were fixed, and identified an older-client update compatibility risk.

On 2026-12-11 the coordinator reported that GOAT 2 has no stable GA installs and that its first nightly is used internally on macOS 14 or later. On that basis the coordinator explicitly accepted the pre-1.0 nightly risk that an existing macOS 13.0–13.4 client could update to a 13.5-only app and be unable to launch it. This is a reported rollout decision, not a verified inventory of installs.

**Before stable GA:** add signed `minimumSystemVersion` feed gating and an enforceable migration or serving strategy for already-installed clients. Those clients do not read the new field, so adding the field only to new clients cannot protect them. Verify the old-client negative case before publishing a release that raises the floor.

## Verification

Observed on `efa5106326ad59e556d75dcf625a1c064e666472`: desktop tests 1,462 passed, 6 skipped; release/fuse/ABI tests 188 passed, 8 skipped; `pnpm -r typecheck`, `actionlint .github/workflows/goat2-release.yml`, and `node scripts/check-discipline.ts origin/goat2 HEAD` exited zero. The review reported `pnpm check:ratchets` exit zero on that head. On the preceding code head `ed875144342f69b777492fd78e8e1dbf4c571a62`, parity had zero findings. A scratch ad-hoc signed standalone Node carried `allow-jit` and ran a JIT workload.

NOT RUN: full signed macOS application build and notarization, real packaged Windows/Linux launches, real macOS 13.0–13.4 update, and real pinned Node minimum-OS inspection. The listed skipped tests did not run. No Rust or `goat2-host-device` tests were run.
