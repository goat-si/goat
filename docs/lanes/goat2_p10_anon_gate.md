# Lane goat2_p10_anon_gate

Part 10, owner decision 2026-11-29: without an account GOAT uses no GOAT cloud and machines connect over Tailscale only.
Branch `goat2_p10_anon_gate`, GOAT-managed worktree on lidge (Linux), base `goat2` `2dc26716a3`. Class C4 (Pen relay
gating, account state). Brief: make the Pen anonymous relay gate cover start, logout, bind/unbind and restart, flip its
default, and keep the owner's already-paired fleet unchanged.

## What the code did (base `2dc26716a3`)

The coordinator's scan said the gate "exists but defaults off". On the base, every shipped start path already ran it on:

| Path | Where | Gate |
|---|---|---|
| `goat2-pen up` by a person (also from `login` and `join`) | `pen/internal/cli/up.go:36` (flag default `true` since `8d70b71b9e`), passed down through `--spawn-daemon` (`up.go:236-238`, `up.go:285-288`) | on |
| service start and restart (systemd, launchd, Windows task supervisor) | `up.go:56-58` restores the `zero-relay-anonymous` file `up.go` writes at install (`up.go:149`); no file or an unreadable one falls back to the flag default `true` (`up.go:337-347`); the Windows supervisor restarts `up --foreground --service` (`service_task.go:402`) | on, unless a person installed with `--zero-relay-anonymous=false` |
| GOAT host's Pen supervisor | `crates/goat2-host/src/pen_supervisor.rs:306` passes `--zero-relay-anonymous` | on |
| environment-only options | `pen/internal/cli/common.go:154` read `GOAT2_PEN_ZERO_RELAY_ANONYMOUS` with default **off**; `runForeground` overrides it (`up.go:186`), so no shipped path used it | off (dead default) |
| test helper `startDetached` | `up.go:215` hard-coded **off** | off (tests only) |

When the gate is on, `allowRelayUplinks` (`pen/internal/daemon/account.go:829` on the base) allows the relay to a node that
is signed in (a local account or an entitlement) or one that is meant to be reached (`daemon/reach.go:21-33`, coordinator
rule 2026-12-04, P0 `89a5105ab4`): a member of a mesh with another member, a node holding a live join invite, or a host
with a paired phone or a live pairing code. Per path:

| Path | Base behaviour | Gap |
|---|---|---|
| start, solo anonymous node | zero uplinks, halted `anonymous` (`daemon.go:598-615`) | none |
| `goat2-pen logout` | forgets the node at the login service and deletes `login.json` only (`cli/login.go:431-457` on the base). The daemon keeps `account_state.json`, the entitlement and its relay uplinks | **yes**: a signed-in solo node stays on the relay after logout, and is signed in again at its next start |
| daemon logout (`account.logout` op, the host's Sign out) | gated: stops every uplink, halted `signed-out` (`account.go:1313-1318` on the base) | **yes**: a member still meant to be reached drops its uplinks, and the next recheck (30 s) dials them again |
| bind (this node's own `login-bind`) | `syncLocalAccountFromBinding` signs the daemon in and reconciles (`account.go:766-815`) | none |
| unbind (`account-unbind`, or a replicated unbind) | `bindAccount(nil)` then `AccountLogout` (`control.go:353-368`, `daemon.go:938-942`) | same bounce as daemon logout |
| restart | `loadLocalAccountState` reads `account_state.json` and the entitlement; nothing else carries a sign-in | none once logout clears both |

## PRD rules (goat2-design `prd-src/part10`, origin/main)

- `connect.md:33,59,63`, `identity.md:36,149-150`, `index.md:20,30,124`: without an account, no relay at all; machines
  connect over Tailscale (and its own relaying). Relay, push, public gateway and GOAT VM need an account.
- `identity.md:190-192`: **Sign out on this machine** (`pen logout`) takes this machine off the account's list and
  leaves it in the mesh; **Disconnect account** (`pen account unbind`) makes the whole mesh anonymous again, keeping
  invites and connections.
- `identity.md:158-183`, `index.md:14,72` (completion 5): signing in on any machine binds the same mesh; nobody pairs again.

GOAT 1 prior art (`916b5ccc`): Pen 1 has no gate; every node keeps an uplink on every relay in its list
(`apps/pen/README.md:68-73`), and `pen logout` forgets the node and deletes `login.json`
(`apps/pen/internal/cli/login.go:403-430`), because the Pen 1 daemon held no account or entitlement of its own. GOAT 2's
daemon added `account_state.json` and `entitlement.token`; its CLI logout was never taught to clear them.

## Open questions

- **LAN/mDNS direct for anonymous**: PRD `index.md:126` `권장 기본값 (제안)`: allowed together with Tailscale (no GOAT
  cloud cost). This lane does not touch the direct listener or mDNS; they are not relay paths.
- **First join bootstrap**: the PRD's anonymous join is Tailscale discovery plus a six-digit code (J2, `identity.md:36`,
  `index.md:67` completion 2). Pen has no join without a relay: an invite token carries relays only
  (`daemon/control.go:543-591`), and a phone QR refuses zero relays (`docs/lanes/goat2_mobile_direct_tailscale.md` row
  7). The 2026-12-04 invite exception is what lets an anonymous mesh grow today.
- **The owner's fleet** is not account-bound: on lidge `goat2-pen account` prints `none (machines join by invite)`, 25
  members, every path `relay`. It stays reachable only through the 2026-12-04 multi-member exception.

**Decision (coordinator, 2026-12-05, option 1):** keep the 2026-12-04 exceptions for unbound meshes with several members
for now; land the fixes below. The strict PRD flip is a follow-up (next section and `docs/backlog/P2.md`).

## What this lane changes

| Path | Before | After |
|---|---|---|
| `goat2-pen logout` (`cli/login.go:432`, `signOutDaemon`) | deletes `login.json`; daemon stays signed in and on the relay | also signs the daemon out (`account.logout` op). When no call reaches a daemon (a dial failure does not prove none runs) it writes `signout.pending` (`daemon.RequestSignOut`, `daemon/signout.go`), asks the socket once more, and waits up to 2 s for a daemon to take the request, else says it is pending. A starting daemon honours the request after its socket exists and before its first uplink (`daemon/daemon.go:501`); a running one checks every second (`signOutLoop`). Either way it is a full `AccountLogout` (push devices revoked). A sign-in on the node, or any successful sign-out, removes the request. `login.json` goes last, so a refused logout can run again. Without `login.json` it still signs the daemon out and says so when the daemon held an account (`AccountLogoutResult.hadAccount`). A solo gated node leaves the relay |
| daemon logout / unbind, gated (`daemon/account.go:1326-1340`) | stops every uplink, recheck reopens them | stops them only when the node is no longer allowed the relay; a member still meant to be reached keeps them (and redials once without the entitlement when it had one) |
| env-only daemon options (`cli/common.go:156`) | gate off unless the env says on | gate on unless the env says off (same default as the flag and the host) |
| `startDetached` helper (`cli/up.go:215`) | gate off | gate on (the `up` default) |
| start, restart, bind, service restore, host supervisor | unchanged | unchanged |

Owner's fleet: unbound, 25 members, gated by the host. `allowRelayUplinks` and `meantToBeReached` are unchanged, so
every member keeps its relay; a logout on one of them no longer bounces its uplinks
(`TestALogoutKeepsTheRelayUplinksOfAMemberThatIsMeantToBeReached`). Nobody on the fleet is signed in through
`goat2-pen login` (no `login.json`/`account_state.json` on lidge), so the new logout path does not run there.

## Tests

Red first (fail on the base, pass after):

- `daemon/anonymous_gate_test.go` `TestALogoutKeepsTheRelayUplinksOfAMemberThatIsMeantToBeReached`: 5/5 red on the
  base (`1 new dial(s)`: the logout closed the uplink and the recheck dialed it again).
- `cli/logout_gate_test.go` `TestLogoutSignsTheDaemonOutAndASoloGatedNodeLeavesTheRelay` and
  `TestLogoutWithNoDaemonRunningSignsTheDaemonOutAtItsNextStart`: red on the base (`goat2-pen logout left
  account_state.json`).
- Review r1 P1: `TestLogoutWhileTheDaemonIsStartingSignsItOutBeforeItsFirstUplink` (a daemon that loaded its account in
  `New` before the logout, socket not yet open): red on the round 1 head `b3b9467b31` (`came up "connecting" with the
  account it loaded before the logout`).
- Review r1 P2: `daemon/anonymous_gate_test.go` `TestAPendingSignOutRevokesThePushDevicesAndDialsNoUplinkAtTheNextStart`
  and `TestASignInEndsAPendingSignOutSoARestartKeepsIt` (new API; no base to fail on).
- Review r2 P1: `TestARunningDaemonTheLogoutCouldNotReachSignsOutThroughTheRequest`: red on the round 2 head
  `34f458ac8b` (`the running daemon never took the request`, with only `SignOutPending` added so it compiles).
- `cli/up_test.go` `TestDaemonOptionsWiresZeroRelayAnonymousAndPushRevoker`: red on the base (`ZeroRelayAnonymous
  defaulted to false`).

Characterization (green on the base, pinned so later changes keep them):

- `TestASoloAnonymousNodeMakesNoRelayUplinkAttemptAtStartAfterLogoutUnbindOrRestart`: counts `/v1/node/` dials on the
  relay; zero at start, after a logout, after an unbind and after a restart; a sign-in and a bind open it in between.
- `TestASignedInNodeKeepsItsRelayAcrossARestartWithTheGateOn`.
- `TestABindOnOneMemberReachesAGatedMemberWithoutPairingAgain`: the binding reaches the gated member over the mesh;
  its node id, mesh id, two members and relay are unchanged through the bind and a restart.

## Follow-up: the strict PRD flip

An unbound mesh then gets zero relay whatever its size. It lands only after all of:

1. (a) Tailscale join (J2: tailnet discovery plus a six-digit code) works without a relay.
2. (b) a phone pairs and dials over a direct QR with no relay.
3. (c) a grandfather marker keeps meshes paired before the flip on the relay until they bind.
4. (d) the owner binds the fleet (one `goat2-pen login` on mbp-hub; the binding replicates, nobody pairs again).

## Results

Review round 1 (gpt-6.1-terra xhigh, fresh): CHANGES at `b3b9467b31`. P1: `ErrNotRunning` only means the socket dial
failed; a daemon loads its account in `New` before `Run` takes `daemon.lock` and opens the socket, so an offline file
cleanup could leave a starting daemon signed in with its relay uplink. P2: the offline cleanup dropped
`PushDeviceIDs` without `OnPushRevoke`. P3: "not signed in" printed after a real sign-out. All three fixed as above
(the persisted request replaces the offline cleanup).

Review round 2 (gpt-6.1-terra xhigh, fresh, static: the shared review lock was held): CHANGES at `34f458ac8b`. P1: a
running daemon whose socket the logout could not reach (full backlog, dial timeout) never read the request, which only
`Run` checked at start. Fixed: `signOutLoop` checks every second, and the CLI waits up to 2 s for a daemon to take the
request before it reports it pending. P2: a daemon that checked just before the CLI wrote the request may dial its
uplinks with the account before the CLI's second call is served (control is served after `startUplinks`). That daemon
started before the logout; it signs out when the second call or its loop reaches it, as any running daemon does. The
comments no longer claim "before its first uplink" for that case.

Fresh delta check (gpt-6.1-terra xhigh) at `f665457861`: CHANGES. P1: the loop checked the request, then a sign-in
could land before its sign-out took `acctSave`, and the sign-out cleared the newer account. Fixed: `accountLogout`
decides whether a request still applies under `acctSave`, and every sign-in (`SetLocalAccountState`,
`SetEntitlementToken`, own bind) ends a request and counts a sign-in (`acctGen`) in the same hold
(`signInEndsRequestLocked`); red-first `TestASignInThatLandsWhileTheLoopIsAboutToHonourARequestSurvivesIt` (fails on
`f665457861` with only its pause hook and counter added: `the loop's sign-out cleared the newer sign-in`). P2: the
request vanished before the push revocation and relay teardown, so `goat2-pen logout` could return with the old uplink
up. Fixed: a sign-out removes the request after the teardown, and only when no sign-in came since it cleared the
account (a request still there then asks for a newer sign-out); the running-daemon test's `halted` check now follows
that milestone.

Fresh delta check 2 (gpt-6.1-terra xhigh) at `ebd47fabf4`: no P0/P1 (static only: the shared review lock was held by
another review, so it ran no tests). Fixed forward: P2, concurrent sign-outs could end a request while another's push
revocation still ran: `logoutMu` runs sign-outs one at a time. P2, a failed write of the cleared account files returned
before push revocation and lost the devices: revocation and teardown now run first, then the error, request kept;
red-first `TestASignOutThatCannotRemoveTheAccountFileStillRevokesAndTearsDown` (fails on `ebd47fabf4`: `never revoked
the push devices`). P3: the new tests bound every wait (`context.WithTimeout`), and the pause hook is released on every
path.
