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
  The full read correctly rejects both cases. Wait for a valid answer within one deadline.
- GOAT 1 at `916b5ccc1b2` uses a list RPC and refreshes the ordinary and deleted-inclusive
  variants in `packages/client-runtime/src/state/channels.ts:174-186`. Its server reconciles
  membership before listing in `apps/server/src/channels/ChannelBotMembers.ts:615-621`.
  The direct owner and per-stream proof are specific to GOAT 2.
- The independent Astra design audit found no blockers. Test the bootstrap handoff near the
  deadline, both revision orders, stale reads, and the distinction between preparing and legacy status.

## Observed before the fix

`pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.initialRoster` passed
54 existing tests. With the real RPC session and synthetic socket frames, all six new cases
failed. The live edit returned `delivery_failed` instead of the two names. The reset after
wake, both membership update orders, delayed ready owner and takeover also failed early.
