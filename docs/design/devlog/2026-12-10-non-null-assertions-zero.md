# 2026-12-10 non-null assertions to zero (Part 3 Ratchet Zero)

Branch `goat/66866c82`, based on `goat2` f0baf26035 (after #4973 left 15 assertions outside apps/web).

## What changed

The last 15 non-null assertions outside tests are gone and the `non-null-assertions` ceiling in
`scripts/ratchets.json` is 0. No other ceiling moved.

- `apps/forge-helper/src/host/process.ts` (12): `childPipes()` collects the child's stdin, stdout and stderr and, on
  unix, the wrapper's fds 3-6 (lifeline, control, launch, failure) once, right after spawn. A missing pipe (Node opens
  every `"pipe"` entry, so this means a broken runtime) marks the run as a spawn failure, closes the child's stdio and
  ends its tree (SIGKILL to the unix group, `taskkill /t` on Windows) through the normal close path, so the run keeps
  its permits and fails with `VcsProcessSpawnError` only after the tree is gone. The wrapper has not been told to launch anything at
  that point. `kill()` closes the lifeline and launch pipes through the same struct. The pid handed to `beforeHandoff` is narrowed (a missing pid
  goes through the existing spawn failure path), `waitGroupGone` checks both regex groups, and `notFoundDetail` is
  read once.
- `apps/desktop/src/hostSupervisor.ts` (2): `#decideEnd` takes the pid its two callers already checked. The group
  signalled on "Restart GOAT host" comes from a `ProvenHostRecord` (`apps/desktop/src/hostOwnership.ts`):
  `proveReplaceable` already refused a record whose pgid was null or differed from its pid, and the type now says so.
- `apps/engine-helper/src/engines/opencode2/session.ts` (1): a child-session terminal event must carry a session id
  before it completes or detaches subagent tools. An event without one used to match subagent tools whose child id was
  still unknown and detach them with no child id.

## Verification (Node 26.12.1, the pinned version)

- `apps/forge-helper` `pnpm test`: 238 + 325 pass, 0 fail. `apps/engine-helper` `pnpm test`: 658 pass, 0 fail.
- `apps/desktop` `pnpm test`: 1365 pass, 6 skipped, 1 fail under parallel load (`AutomationPorts.test.ts` tab cap;
  passes 3/3 alone, untouched file). `bootBundle.test.ts` passes; boot chunk 197,209 B (base 197,136 B) against the
  200,000 B budget.
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` (non-null-assertions 0 / 0),
  `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- Under Node 22 some engine-helper and desktop tests are cancelled ("Promise resolution is still pending") on base and
  head alike; use the pinned Node 26.

## Review

Codex gpt-6.1-terra xhigh (A-Gate + C-Gate), round 1 PASS with no P0/P1. Its P2 (the missing-pipe path resumed at
once, before the tree was confirmed gone, with no tree cleanup on Windows) is fixed: that path now goes through
`kill()` and the shared close handler. It also confirmed the only consumer of `proveReplaceable` compares the pid,
never the record object, and that a root event without a session id is already refused earlier in session.ts.

NOT RUN: a fault-injection test for a missing child pipe (spawn is not injectable in process.ts and Node always returns
requested pipes); Windows execution of the forge-helper spawn path (fast CI covers typecheck only).
