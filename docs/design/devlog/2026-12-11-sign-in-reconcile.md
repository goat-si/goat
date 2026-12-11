# Sign-in reconciliation

## Goal and audit

Return from browser sign-in to an accurate account state. At baseline `ef7957215cd955d0c6eef8117cdbc4d392682a13`, MCP and source-control sign-in only polled pending status, while a completed provider flow could display stale probe text and a sign-in action.

## Decision

A shared, event-driven coordinator coalesces focus and visibility events, with one in-flight operation per registration. Explicit kind requests bypass the pending predicate. Provider probes are bounded to a recent local start and throttled per instance. Existing pending polls remain fallbacks. The provider confirmation state waits for authentication to appear in the probe.

## Verification

The focused coordinator test was run before implementation and failed because the module did not exist. On the working tree, the focused unit run passed 50 tests across 10 files, and `pnpm check:i18n` reported 0 problems. The branch is based on `ef7957215cd955d0c6eef8117cdbc4d392682a13`. Final gate output is recorded in the lane report.

NOT RUN: packaged app visual inspection; host-push integration belongs to the coordinating lane.
