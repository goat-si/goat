# First direct Hub roster on mobile

## Plan and evidence at f228f8aa9b7

The managed branch goat2_botopen1215_live starts at 4f6ac622f7. Verified with
`git diff --exit-code f228f8aa9b7 4f6ac622f7 -- packages/client-runtime packages/goat2-client packages/contracts packages/contracts-rs crates apps/mobile` that the relevant trees match.
GOAT 1 at bd37d35b33 uses the ordinary list query in
`packages/client-runtime/src/state/channels.ts:174-186`. The elected Hub proof is new to GOAT 2.

- `crates/goat2-host-ws/src/ws/cards_answer.rs:11-14,236-306` sends all bots even on resume.
  The remote branch can hold the cursor for two seconds per
  `crates/goat2-host-ws/src/ws/cards_feed.rs:250`.
- `crates/goat2-host-core/src/core/commands/ws_host/pool_status.rs:129-141` supplies the applied
  physical map and omits the remote main pointer on a direct Hub.
  `apps/mobile/src/features/goat-bot/mobilePoolOwner.ts:145-169` filters active, local profiles.
  It can accept a subset with a main, so the runtime must check every ID before returning.
- Keep this C3 change inside the runtime. Observe the existing status and shell subscriptions.
  Prove the initial active set with bounded, stream-specific provenance. Revalidate the owner,
  profile projection and thread identities on the list read. Leave general catch-up and the
  separate status and send readers in `packages/client-runtime/src/goat2/botMethods.ts:408-444,716-734`
  on their existing paths. Remove the list-specific wake to roll back.

Use a synthetic host, the real runtime, and a held catch-up frame. Check the package suite,
typecheck, discipline and ratchets. The parent owns native verification and PR delivery.

## Observed regression and decision

- At `cacd674936` the real RPC session with a synthetic host saw both profile revisions,
  but the list remained pending until catch-up. The returned IDs after catch-up were correct.
  At `c99878701d`, `pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.initialRoster`
  failed 5 of 27 checks. A late first status also failed to wake the list. An interrupted
  shell, an expired wait and a previously completed shell could yield incomplete or stale rows.
- The Grok plan audit flagged cursor reuse, incremental removal, shared readiness and ordering
  between queued consumers. At `1d5addd5a3`, under `packages/client-runtime/src/goat2/`,
  `wire.ts:441-458` observes only the subscriptions selected by `session.ts:1059,1079`
  and `shellMethod.ts:814,1018,1026`. Receipt invalidates stale proof before either queue runs.
  Each shell starts empty. A local reset clears the proof. Remote resets and repeated catch-up
  frames never replace the roster. The ordinary GOAT 1 list honors deleted members after
  reconcile at `bd37d35b33`, `apps/server/src/channels/ChannelBotMembers.ts:615-621`.
- `botMethods.ts:62-202,589-636` uses the existing profile map with weak sets of current
  objects and up to 1,024 active IDs. Ordinary thread cards do no roster work. The waiter checks
  cardinality before inspecting the complete set. One active main, local unique sessions,
  local tabs, strict roles and successful projection of every expected physical ID are required.
  An incomplete pooled read fails on catch-up or expiry. No secondary request, general
  snapshot flag, cursor, persistence or send authorization changed.
- A live status reducing and restoring membership before the corresponding cards could
  resurrect an old profile. The new regression failed on `288cc31ffd`. Discard removed or remapped IDs immediately.
  The ready status must match the full requested owner identity.
  Three additional red tests demonstrated identifier trimming during contract projection.
  Reject those identifiers before projection.
- The coordinator and independent Grok implementation review found that clearing all
  profile evidence on a non-ready status broke recovery without a replay. At `5a3fe059a2`
  five new cases failed. The fix at `1d5addd5a3` keeps complete current-shell evidence
  separate from early owner evidence. An initial waiting status can precede fresh profiles
  and the first validated owner. After owner loss or re-election, a complete shell can serve
  unchanged mappings once the latest owner is ready. Older unpooled status can satisfy a
  direct list only at full catch-up. A missing owner after a pooled status cannot.
  An additional red case showed an obsolete queued cursor could seal a local reset.
  Match the actual catch-up frame to the current answer. No numeric conversion of counters.

## Verification on 1d5addd5a33f8345786d93e19c7b06ae484eee15

- `pnpm --filter @goat2/client-runtime test --maxWorkers=4` passed 4,895 tests across
  415 files, including 43 in `botMethods.initialRoster.test.ts`. Lines 74-117 hold catch-up
  and verify a complete list, one status subscription, one cards subscription, and separate
  shell, ordinary list, status and send gates. No elapsed device latency was measured.
- `pnpm --filter @goat2/client-runtime typecheck` exited 0.
- `pnpm --filter @goat/mobile test --maxWorkers=2 mobilePoolOwner useMobileBotRoster`
  passed 60 tests. `pnpm --filter @goat2/client test --maxWorkers=2 hostStatus` passed 19.
- `pnpm check:ratchets` passed with 353 of 353 runtime production files. An earlier
  separate utility exceeded the cap and was folded into the bot store. The cap is unchanged.
  `pnpm lint:oxlint` on the five changed TypeScript files exited 0.
  `node scripts/check-discipline.ts 4f6ac622f7 HEAD` found zero violations and
  `git diff --check 4f6ac622f7 HEAD` exited 0.
- NOT RUN: native builds, device checks, hosted CI and PR delivery. The parent owns them.

## Integration follow-up on standalone and overlapping reads

The coordinator reported a P1 on `466b03e470`. Observed with
`pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.initialRoster`
at `143b61b5c7`, 5 of 49 tests failed. An owner-only list sent zero cards requests,
two mixed reader orders failed to consume the one-shot answer and both shell close orders
lost the pending read. The simultaneous startup control still used one request.

At `fcf6b462a384b3df7dc59a076ad4067224141259` under `packages/client-runtime/src/goat2/`:

- `shellMethod.ts:354-365,821,1025-1033` claims each shell on subscription before
  persistence and ties its proof to the lifetime of that stream.
  `wire.ts:102-172` holds bounded active row references for one answer.
  `botMethods.ts:73-179` checks one stream at a time. Closing a peer leaves the
  surviving stream eligible. A removal invalidates the ID across the wire.
- `botMethods.ts:229-233,461-521,577-631` coalesces concurrent standalone readers
  onto the existing local cards request. They require that request's catch-up
  and a fresh complete answer. Nothing retains the one-shot result for a later call.
  A concurrently starting shell claims the stream before the request is sent.
  If the shell starts after a one-shot went out, it cancels that subscription
  and the waiting reads require the shell's own rows.
- `botMethods.initialRoster.test.ts:543-734` includes both reader orders, partial
  and stale retries, cancellation, refusal, timeout, remapping and overlap.
  The delayed handoff, concurrent fork and remove-then-restore cases also failed
  during implementation before their respective guards. The focused suite passed
  all 54 tests. Runtime typecheck, scoped oxlint, discipline and diff checks passed.
  Mobile roster tests passed 60 and the client status suite passed 19.
- `pnpm --filter @goat2/client-runtime test --maxWorkers=4` passed 4,906 tests
  in 415 files. `pnpm check:ratchets` passed, including the unchanged runtime
  production file limit of 353.
- NOT RUN: coordinator-owned Terra re-review, native device checks, hosted CI and PR.
