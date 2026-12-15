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
