# Pen sign-in: "the sign-in code expired" right after the OAuth callback (#4131)

## Goal
After a person finishes Google (or GitHub) sign-in in the browser and the loopback callback page says
"Signed in", the app either signs in or shows the real reason it could not. It never says "the sign-in
code expired" for a code that this machine's Pen daemon already redeemed.

## Baseline & Audit Evidence
Baseline `6a58c05b5a` (origin/goat2, 2026-12-07).

- Reported (#4131, Windows 11, Nightly 20261207.2): the callback page reports success, the app shows
  "the sign-in code expired; run goat2-pen login again" with 9:40 left on the timer, no
  `account_state.json`, `authenticated: false`. The clock was checked against the auth service's
  `Date` header. A later comment reports the same on macOS for a second machine of an account
  whose first machine has an empty relay.
- Inferred from code: one device code is finished by several `account.login.complete` calls at once:
  - the app's long poll: `apps/web/src/auth/cloudAccountClient.ts` `startLoginCompletionPolling` ->
    `POST /api/account/login/complete` (`crates/goat2-host-ws/src/account_http.rs` `post_login_complete`,
    host timeout 180 s). Pen runs the op on the daemon context (`pen/internal/daemon/control.go`
    `d.do(ctx, req)`), so after the host gives up Pen keeps polling and the app sends another call;
  - the poll the callback starts: `crates/goat2-host-ws/src/account_oauth_handoff.rs`
    `spawn_pen_login_completion` (interval 1, expiresIn 120, result discarded).
- The service hands the token out once and answers later polls 410 (`pen/internal/logintest/logintest.go`
  `token`: `state == "done"` -> 410), which `pen/internal/login/client.go` `Poll` maps to `ErrExpired`.
  The callback's 1 s poll usually wins, so the app's poll gets "expired" at once, and whatever the winner
  hit afterwards (for a second machine: register 409 `mesh_mismatch`, "registered with another mesh")
  was dropped.
- Checked and ruled out by reading code: clock or expiry math (expiry is relative `expiresIn`), callback
  port (the callback reached the host), state file paths and Windows locking (`pen/internal/state`
  retries Windows replace races; the state write is never reached when the poll fails), browser
  arguments (the browser reached the callback).

## Decisions
- Fix in Pen, not in the host or web: one flight per device code in the daemon
  (`pen/internal/daemon/login_flight.go`). Concurrent calls share the flight's outcome; a final
  outcome (token redeemed, or the service ended the code) is kept for 10 minutes (the code's
  lifetime) so a later call gets it too. Each call keeps its own `expiresIn` while waiting; a
  waiter leads a new flight when the leader stopped on its own deadline. Sign-out forgets kept
  outcomes. Codes are keyed by SHA-256, never logged.
- The second-machine cause (first machine's relay empty, the second machine registers its own solo
  mesh) is out of this slice: with the fix the person now sees "this Google account is registered
  with another mesh" instead of "expired". See Open Gaps.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_4131_win_pen_login` | fix-4131 lane | red test `49accc8a3f`, fix `63bf9ae458` | open (2026-12-07) |

## Verification Proofs
- Red on base (Linux): `go test ./internal/daemon/ -run TestDeviceLogin` with the base daemon files
  (Go overlay) -> 3 FAIL, each "the sign-in code expired; run goat2-pen login again".
- Green (Linux, `63bf9ae458`): `-run TestDeviceLogin -count=3 -race` ok; deadline tests `-count=30` ok;
  `go test ./internal/login/ ./internal/cli/` ok; `./internal/daemon/` full ok.
- Windows and load proofs: see the dated notes below.

## Open Gaps
1. Second machine of an account: `AccountLoginCompleteDevice` registers this node's own mesh and never
   joins the account's offered mesh (the CLI's `goat2-pen login` does, `pen/internal/cli/login.go` `join`);
   the first machine's relay can stay empty after sign-in (#4131 comment). Related: #4252. Next step: an
   issue for the relay and a lane for the desktop join.
2. First-run "Pen daemon is not running" for 4-5 minutes when `~/.goat2/pen` is missing (#4131 comment).
   Not reproduced here.

