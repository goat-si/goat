# Direct Hub retry after an empty resumed answer

## Host trace and scope

Starting point `09aa59ea84aba0c5dfa5754c0511f9f59bddd6d7` (#6083). Source inspection
makes an empty answer followed by Ready plausible. The coordinator's iOS observation
does not establish a cause or a particular host transition.

- Under `crates/goat2-host-ws/src/ws/`, `cards_answer.rs:201-266,284-306` waits
  for operational startup and queries bots even on a cursor resume. The cursor alone
  does not suppress them. `cards_feed.rs:130-142,201-216` forwards visible changes
  and answers again on lag. No replay is guaranteed on a status change.
- Under `crates/goat2-host-core/src/`, `core/commands/ws_host.rs:320-326` calls
  `bot/commands/roster.rs:22-40,66-78`. Frozen writes or a missing installed view
  can project zero profiles. See also
  `crates/goat2-host-mesh/src/control_plane/roster.rs:161-185`. In
  `core/commands/ws_host/pool_status.rs:73-76,124-137` a pending grant or missing
  brain may also yield Preparing without necessarily hiding profiles.
  `crates/goat2-host-bot/src/bot/auto_hub.rs:542-558` reconciles, thaws and resumes
  the keeper without directly replaying the profiles.
- Phone rules in `crates/goat2-host-ws/src/ws/phone_policy.rs:155,184-194` require
  orchestration read access for cards. Local `list_bots` is desktop only.
  `phone_denial.rs:51-57` returns `not_authorized` for a refused subscription.
  GOAT 1 at `916b5ccc1b2`, `packages/client-runtime/src/state/channels.ts:174-186`
  refreshes both list RPC variants. GOAT 2 must prove a complete direct answer.

## Plan and red test

In `packages/client-runtime/src/goat2/botMethods.ts:580-645` the bounded wait can
expire repeatedly when no profiles follow the ready owner. Arm recovery only after an
incomplete live read expires. On the next matching call share one private local cards
answer, require its own catch-up and full validated set, and discard it on invalidation.
Keep all writes, permissions and shell state separate. The independent Astra design
audit recommended an initial project page and letting fresh live rows satisfy the
original wait if they overtake the private answer.

Observed `pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.initialRoster botMethods.refetch`
with production unchanged. All 60 existing tests passed. The new RPC session test
restored a cursor and baseline, received zero profiles at catch-up while Preparing,
then Ready with three mappings. After the first timeout, Retry still showed only
one cards request in the socket history.

## Expanded acceptance and failed approach

The red test is pinned at `4f4a238fe7ffcecbc992d9f110ceca4409f02314`. A detached
read at `3ac2545bf83ff41b6767710c4195cc7ade7a42eb` could return three names, but
the coordinator required the selected chat to open and send through the live shell.
Adding that check returned no status thread instead of `home-ops`. The original
implementation review also identified cancellation before an edit's terminal
reply. A test reproduced a second request while the host still owed that reply.
The detached list result was discarded as a design.

Four further red cases caught a stale dispatch after a shell refresh. A changed
owner, a queued removal, a retired cursor or a refused subscription could still
leave a usable address in the bot map. This justified the coordinated change to
`botChannelMethods.ts`. Two earlier edit races and two subscription refusal
cases also failed before their respective guards.

## Live refresh at `df57a2443be128ae191da8cf5bb1ade4d8032aa9`

Paths below are under `packages/client-runtime/src/goat2/`.

- `botMethods.ts:107-199,650-804` arms the next matching read only after an expired
  wait on a single settled live shell missing a mapped ID. Readers share one
  cancellable attempt. The original three-second budget includes any wait after
  invalidation. A new attempt requires another caller. Ordinary reads start no
  refresh. An explicit missing read grant or a phone refusal blocks recovery.
- `shellMethod.ts:816-828,1030-1041` and `wire.ts:540-588` resume the live shell
  with its full current cursor, remote selection and a fresh subscription ID.
  The host supports separate IDs in
  `crates/goat2-host-ws/src/ws/connection/dispatch.rs:38-71` at the base.
  The original stays subscribed until the successor proves its own complete,
  projectable roster at catch-up. The successor then takes over the original queue
  and lifetime. The shell clears its old bot evidence and processes the actual
  incoming frames. Only that consumer populates shared profiles. Late old-ID
  frames cannot reach the shell. A failed attempt releases the successor.
- This path requires a current, nonpartial, resumable shell. It rejects a reset,
  stale cursor, concurrent roster mutation, changed mapping, or an answer exceeding
  4,096 frames. There is no general shell restart or automatic subscription loop.
  `wire.ts:194,361,407-416` keeps sent edits outstanding through caller cancellation
  until the reply or wire close.
- `botMethods.ts:607-628` checks live proof again for owner-scoped status.
  `botChannelMethods.ts:375-398` rechecks the selected profile and target after
  attachment preparation. The phone host enforces the live grant, including
  orchestration operate for send input (`phone_policy.rs:264-265,334` at the base).
  The send uses the caller's original idempotency key. Recovery never resends it.
- `botMethods.refetch.test.ts:125-178` uses a real session with a synthetic
  socket. The first list expires, Retry returns three profiles, status resolves
  the selected member, its thread subscription delivers a snapshot and exactly
  one send reaches that thread with the expected owner. The successor continues
  to deliver live edits and unsubscribes on shell close. Lines 180-464 cover
  cancellation, owner and stream races, refusal, stale sends and invalid answers.

## Independent review and corrections

Astra found two blocking defects at `df57a2443b`. With the tests synchronized on
actual profile revision notifications, the focused roster run reproduced three
failures among 103 tests. A broadcast before a successful edit reply and an
unchanged tab operation each lost the live object identity. Refusal before a
successful refresh still allowed a send from the old partial cache.

At `630b1fb61cc09177ea286537edc64dd71dd7ec7d`, `botMethods.ts:322-330` keeps
the live object only if it already occupies the cache and the entire response
equals it. A changed reply still needs the live broadcast. Lines 613-619
reject refused wires before any owner-keyed fallback. `wire.ts:549-558` also
stops ingress as soon as a replacement burst is rejected. Tests at
`botMethods.refetch.test.ts:466-542` cover both reply orders, a no-op tab,
a refused partial roster and a burst over the cap. Astra re-reviewed these
changes and passed both blocker fixes and the ingress change.

## Verification at `630b1fb61c`

- `pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.initialRoster botMethods.refetch botChannelMethods shellMethod wire.test.ts`
  passed 208 tests across nine files.
- `pnpm --filter @goat2/client-runtime typecheck` and `pnpm lint:oxlint` on the five
  changed TypeScript files exited 0.
- `node scripts/check-discipline.ts 09aa59ea84 HEAD` found zero issues.
  `git diff --check 09aa59ea84 HEAD` exited 0.
- `pnpm --filter @goat2/client-runtime test --maxWorkers=4` passed 4,966 tests
  across 416 files. `pnpm check:ratchets` exited 0 without ceiling changes.
- NOT RUN: host builds, device tests, mobile app suites, workspace-wide typecheck
  and hosted CI. Device causality remains open. The coordinator owns PR delivery.
