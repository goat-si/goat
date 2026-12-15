# Direct Hub roster recovery during reconnect

## Plan and audit

The native migration coordinator reported a missing roster and `delivery_failed` through a retry on iOS.
The session tests below isolate a possible cause. They cannot establish which frames reached that device.

On `2ba047bb7d369758440b6ddee684ab660f6bd51d` (includes #6074), paths under
`packages/client-runtime/src/goat2/` show the following order.

- `wire.ts:125-161,519-524` records incoming bot objects before queueing them.
  `shellMethod.ts:1023-1033` applies them and acknowledges each object.
- `botMethods.ts:147-178,580-632` wakes a direct reader on a live stream even while its
  answer is pending. A later reset can also invalidate a wake before the read resumes.
  Validation rejects a pending or reset answer once it observes that state. The plan was
  to wait for a valid answer within one deadline and revalidate after the callback.
- GOAT 1 at `916b5ccc1b2` uses a list RPC and refreshes the ordinary and deleted-inclusive
  variants in `packages/client-runtime/src/state/channels.ts:174-186`. Its server reconciles
  membership before listing in `apps/server/src/channels/ChannelBotMembers.ts:615-621`.
  The direct owner and per-stream proof are specific to GOAT 2.
- The independent Astra design audit found no blockers. Test the bootstrap handoff near the
  deadline, both revision orders, stale reads, and the distinction between preparing and legacy status.

## Observed before the fix

`pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.initialRoster` passed
54 existing tests. At `261a047f739aadc187bff116fb5f71b3a574de99` all six new real RPC
session cases failed with synthetic frames. A live edit, both membership update orders
and a delayed ready owner returned `delivery_failed`. In both same-turn reset cases
(including shell takeover), the read succeeded too soon with the pre-reset names.

## Implementation and independent review

At `60154b80546f8fcb28b76d498ede2d3698682743`, `botMethods.ts:148-179,580-645`
waits for the selected stream's outstanding profiles to be applied and the current owner
and rows to pass the existing read checks. An initial attempt still published old names
during a status callback. Yielding once lets synchronous ingress finish before revalidating.
If that proof changed, the reader registers for another event with only the time remaining.
Shell takeover also consumes the original three-second budget. An interrupted shell epoch,
wire closure or deadline cannot publish a partial answer. A permanently mismatched live
read may now take up to the deadline to fail.

No changes to the wire, shell, owner filters, permissions, status or send paths.
A standalone answer still requires its own catch-up and validation at completion. No
detached rows are retained to wait for a later status. The mobile query keys include
the requested owner, and local profile changes drive refresh in
`packages/client-runtime/src/state/channels.ts:174-195`. The adapter never joins shells
or adds a subscription. Reverting the runtime diff restores the prior wake behavior.

The independent Astra code review on `60154b8054` found no blockers. Its one low-priority
finding was that eventual failure alone did not exclude an immediate failure.
`116c84c350abcff3c6a8d3bc64666d92291b5cfa` adds a pending assertion just before timeout.
The takeover case checks pending at 2,999 ms and failure at 3,000 ms.

## Checks on the code at `116c84c350`

- `pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.initialRoster` passed 60/60.
- `pnpm --filter @goat2/client-runtime test --maxWorkers=4` passed 4,922/4,922 across 415 files.
- `pnpm --filter @goat2/client-runtime typecheck` and `pnpm lint:oxlint` on both changed
  TypeScript files exited 0.
- `node scripts/check-discipline.ts 2ba047bb7d HEAD` found zero issues and
  `git diff --check 2ba047bb7d HEAD` exited 0.
- `pnpm check:ratchets` exited 0 with no ceiling changes.
- NOT RUN: native builds and devices, app suites, workspace-wide typecheck and hosted CI.
  This lane covers the client runtime only. The coordinator owns native validation and PR delivery.
