# Workspace preparation after a stalled read

## Baseline and goal

On `origin/goat2` at `f9f9aaaad904`, a completed read left the folder in backoff
(`crates/goat2-engine-api/src/fs_gate.rs:252-280`). One older call could also exclude
every future read at line 203. Retry should work once the folder answers, including
through a symlink, while the host keeps serving unrelated requests.

Changes on `goat/7f9c5127` are in `d668ee0bc1` (client) and `6ca791a15e` (host).
GOAT 1 at `bd37d35b333b` drops blank lines in
`apps/server/src/orchestration-v2/preparationLog.ts:18-38` but its
`apps/web/src/components/chat/TimelineWorkEntryRow.tsx:324` still accepts any truthy log.

## Decisions and audit

- Each outstanding probe owns its own backoff. Once it returns, only other unresolved
  stalls can keep the warning up. The five-second deadline stays in place.
- Workspace preflight, including Retry, may immediately take the spare permit.
  Ordinary checks must wait out backoff. A queued check revalidates the captured
  probe ID before touching the disk. A successful workspace read observed within
  its deadline retires that ID from status. The original thread still holds both
  permits until it exits. With both folder permits occupied, even Retry fails fast.
- The plan audit identified stale queued admissions and false recovery on errors.
  Recheck both entry points and require a delivered, successful directory read.
  Generic probes return arbitrary types and cannot certify workspace readability.
- Distinguish cached refusal, actual elapsed time and OS errors without another
  filesystem call or logging a symlink target. The shared log filter in
  `packages/client-runtime/src/state/turnItemPresentation.ts:13` feeds the separate
  Web and Mobile projections. Existing Mobile retry routing is unchanged.

## Verification

Before production changes, the delayed completion assertion and symlink Retry test
both failed. The client projection retained an empty string and both Chromium themes
showed a blank disclosure. After the initial fix, the focused Rust run passed 6 gate
and 10 folder access cases and Chromium passed all 6 preparation Retry cases.
On the final source, `pnpm typecheck` passed. Focused client runtime, Web projection
and Mobile work log and setup tests passed 40, 57 and 9 cases respectively.
The PR records the full Rust, browser, lint and review results.

NOT RUN: Physical remount or interactive macOS permission prompt. Tests use a real
symlink and controlled blocking reads. No permission settings changed.
