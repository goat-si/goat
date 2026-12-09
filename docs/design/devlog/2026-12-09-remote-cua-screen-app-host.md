# 2026-12-09 Remote CUA: `screen.app({ host })` over Pen 2 under `remoteLiveAccess.desktop`

Branch `goat2_remote-cua-screen-app-host`, base `origin/goat2` @ `fa78adffd97` (includes #4818 `remoteLiveAccess` and
#4823 `goat.9`). Class C4 (Pen 2 control, computer use, contracts). Out of bounds for this lane: `prelude.js` `hover:`
(cc-03 6B), `crates/goat2-host-cua/src/cua/action_outcome.rs` (cc-02), `crates/goat2-host-screen/src/screen/collab*`
(W4-3), `crates/goat2-phone/` (cc-02 S6).

## Audit (from code at the base)

- `screen.app(query)` is pure prelude logic (`crates/goat2-screen-cell/src/prelude.js` `__app`): targetless
  `list_apps` / `list_windows` / `bind_app` / `launch_app` host calls, then a host-minted targetRef bound to an
  `AppBinding { pid, windowId }` (`crates/goat2-host-screen/src/screen/child/app_call.rs`, `bindings.rs`).
- The dispatcher calls one `AppEngine` per supervisor (`supervisor.rs` `run_with_engine_and_secret_policy`); the port
  (`app_port.rs`) is frozen, so routing must not change `AppBinding` or `AppCallCtx`.
- App targets have no secret fill (`fillSecret` is tab only); secrets live in tab and phone paths.
- `/mesh/rpc` dispatch: capability per body (`goat2-host-peer/src/access.rs` `required_peer_rpc_capability`), then
  `WsHost::handle_peer_rpc_with_access` in goat2-host-core (`peer_dispatch.rs`). The live access fence
  (`goat2-host-kit/src/live_access.rs`) is reachable from `WsHost::live_access`; the screen supervisor was reachable only
  from `McpHost`.
- There is no `screen.phone({ host })` in the base yet (S6 owns it); this slice uses the same Pen 2 and live access
  pieces the remote device tab uses.

## Design

1. Contracts (`crates/goat2-contracts/src/remote_app.rs`): `RemoteAppCommand` (method wire name, args without
   `host`/`targetRef`, the owner's binding, limits, timeout), `RemoteAppOutcome = reply | refused`,
   `REMOTE_APP_CAPABILITY = "remote_app/1"`, `remote_app_need(mutating)` (`view` for reads, `control` for input) and
   `remote_app_carries_secret` (secret-like keys at any depth, `op://` references).
2. Peer RPC (`goat2-host-peer`): `PeerRpcBody::RemoteApp { command }`, `ControlThreads` (full peers; workers and voters
   refused), not an agent write for the Pool brain fence (person surface, gated by the owner's live access).
3. Owner side (`crates/goat2-host-ws/src/ws/remote_app.rs` `serve`, intercepted in `ws/peer/rpc.rs`): method and shape
   checks (no nested `host`), secret refusal, `computerUseEnabled` (person-only, #4146), `remoteLiveAccess.desktop`
   admission (`off` -> `live_access_off`, `view` + input -> `live_access_view_only`, missing fence fails closed), engine
   readiness, ticket re-check right before the engine acts, `REMOTE_LIVE_TICKET` scoped around the call, timeout capped
   at 120 s. A worker gets a definite `not_allowed` instead of a closed stream. Hello advertises `remote_app/1` only with
   a desktop engine and the fence.
4. Caller side (`crates/goat2-host-screen/src/screen/remote_app.rs` `RoutingAppEngine`): `host` on a targetless call
   routes out; a remote bind is rewritten to a synthetic negative pid kept in a route table, so later calls on that
   target route out with the owner's real pid and the dispatcher's targetRef checks stay unchanged. Secrets are refused
   before the transport; remote refusal codes map to fixed local texts (unknown codes become `remote_app_refused` with a
   checked token). `PenRemoteAppTransport` (host-ws) dials, checks the hello capability, sends one request and waits for
   its answer; no answer after sending is `remote_unknown_outcome` (Unknown for input, NotSent for reads). Installed on
   the supervisor by `router_inner` through the new `WsHost::desktop_screen_supervisor`.
5. Prelude: `screen.app` takes `host` (validated) and sends it on every lookup call; later calls carry no `host`.
6. MCP catalog `topic=app`, computer-use skill and `references/apps.md` document `host` and the refusal codes.

Host-core: the exhaustive arm (one line, `goat2_host_peer::rpc::remote_app_off_socket`) and the 3-line
`desktop_screen_supervisor` impl, offset by reusing the identical `derive_schedule_title` (host-ports) and
`invalid_params` (host-ports) instead of host-core copies.

## Verification (head before review)

- Red first: the prelude test `screen_app_host_sends_every_lookup_call_to_that_machine` fails on the base prelude and
  passes on the new one; a mutation of `ws/remote_app.rs` that admits `view` for input and skips the computer-use and
  secret checks turns 3 of the 5 two-host tests red (view, untrusted + computer use off, secrets).
- `cargo test -p goat2-host --test remote_app_pen2`: 5/5 (control serves on the owner only with its real pid; view serves
  reads and refuses click/type/press/launch; off refuses all; worker/voter and computer use off refused; secrets refused
  on both machines; unreachable stays NotSent).
- `goat2-host-screen` `remote_app` unit tests 5/5; `goat2-contracts` `remote_app` 3/3.
- `cargo check --workspace --all-targets`, clippy (`-D warnings`) on contracts, host-screen, host-ws, screen-cell,
  mcp-catalog, host-peer, `cargo fmt --all --check`, `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts` (0 findings).

NOT RUN: a live two-Mac run against the real cua-driver (per-app approval for a caller thread the owner does not know is
decided by the owner's own approval desk; follow-up if it refuses foreign threads in practice).
