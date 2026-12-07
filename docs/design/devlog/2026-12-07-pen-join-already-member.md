# Pen: an approved machine's login ends in "already a member" (#4252)

## Goal
After the host approves a joining machine, that machine's `goat2-pen login` finishes: it fetches the mesh's member
list, installs it and registers, and both machines list the same members. A login run again after an approval (the
first one stopped, or the host restarted) does the same instead of ending in `join refused: already a member`.

## Baseline & Audit Evidence
- Baseline: origin/goat2 `a0578f259` (branch base); origin/goat2 `6a58c05b5` checked on 2026-12-07 for an existing
  fix: no commit or PR names #4252, no open PR touches the login, account-join or relay-auth files (observed).
- Reported (issue #4252): the host lists the device as a member; the device's login retries for over 5 minutes; a
  fresh login ends with "already a member"; the member-list fetch fails with the account token attached and works
  without it. Relays were set by hand on both machines (#4131).
- Inferred from code at `a0578f259`:
  - `pen/internal/login/client.go` Token.Entitlement is the sign-in's entitlement; before registration it is
    fail-closed (`relayAllowed: false`, commit `af8389bfc`). `pen/internal/cli/login.go` relayContext attached it to
    every relay dial of the join.
  - `pen/internal/relayserver/relayserver.go` verifyClientEntitlement refuses such a socket (or any token on a relay
    without a verifier) at the upgrade with close 4401 and a reason; the relay forwards a node's own closes with no
    reason (`pen/internal/relayserver/outq.go` close).
  - `pen/internal/pathrace/pathrace.go` NodeRefused takes any 4401 on a relay path as the node's answer and ends the
    race; `pen/internal/daemon/account.go` SyncApproved maps 4401 to ErrNotApproved, so waitApproval waited silently.
    The account join itself races sockets with ping/pong (`relay.DialRace`), which skips a relay that closes early,
    so the request still reached the host.
  - `pen/internal/cli/login.go` joinLoop's "already a member" branch returned the refusal when every SyncApproved
    failed. GOAT 1 (`origin/dev` `apps/pen/internal/cli/login.go`) has the same branch but no relay entitlements, so
    its dials never carried a token.

## Decisions
- The relay client reads a 4401 that carries a close reason as 4403 (the relay's own refusal), keeping the reason
  for messages. This fixes the path race, SyncApproved, FinishJoin and OpenAny in one place, and works against
  relays already deployed. The relay server is unchanged.
- Login never sends an entitlement whose claims say `relayAllowed: false`: no relay accepts it, and a relay that lets
  anonymous sockets in carries the join without it.
- "already a member" means the join is done: login fetches the member list from that member, then the other listed
  machines, every 5 s for up to 30 minutes (as waitApproval), printing errors other than "not approved yet". Each
  fetch from one member is bounded by 2 minutes (a member's own mesh session bound), in waitApproval too.
- Contract: `pen/protocol/CONTRACT.md` "Close codes", "Account join", "Sign-in" and "Racing a session".

## Branch & Commits
- Branch `goat2_fix_4252_join_already_member`: fix `d7e0243d4`, review P2 follow-ups and this entry in the next commit.

## Verification
- Red first (observed, before the fix): `go test ./internal/cli -run 'TestAnApprovedMachinesLogin|TestALoginAfterTheApproval|TestLoginDoesNotSendADeviceToken|TestLoginRelayContext'`
  failed 5/5: the approved login still waiting 30 s after approval; "join refused: already a member" with and without
  a host restart; the join never queued with only the pre-register token; relayContext attached it.
- After the fix (observed): the same tests pass 5x with `-race`; in `pen/`: `gofmt -l .` empty, `go vet ./...` ok,
  `go test -count=1 ./...` ok, `go test -race -count=1` over relay, relayserver, login, mesh, session, pathrace ok.
- Review: Codex gpt-6.1-terra xhigh, round 1 on `d7e0243d4`: APPROVE, no P0/P1. Two P2s fixed before the PR: an
  unbounded per-member sync context in syncAsMember (now 2 min per fetch, 30 min overall), and the test helper's
  unbounded wait for the queued line (now 30 s). A first version of that helper fired retries while waiting and
  let the stopped first login finish its join, which turned the restart tests red; it now fires none.
- After the follow-ups (observed): `go test -count=1 ./internal/cli` ok 3 of 3; the new tests ok 3x with `-race`;
  `go test ./internal/daemon ./internal/relay ./internal/pathrace` ok; `pnpm check:ratchets` and
  `pnpm -r typecheck` exit 0.
- NOT RUN: a live two-machine run against the production relay and login service (no access from this lane);
  Rust crates are not touched, so no cargo checks apply.
