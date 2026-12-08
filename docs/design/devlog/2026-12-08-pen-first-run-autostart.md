# Pen first run: start the managed goat2-pen on a fresh install

## Goal

On a machine where GOAT 2 has just been installed, `<data dir>/pen` does not exist yet. The host must start its managed `goat2-pen` anyway, so the account routes (`/api/account/status`, `/api/account/login/*`) reach Pen's control socket and the person can sign in. Before this change they answered "Pen daemon is not running." forever (reported on clean macOS and Windows installs and in #4131).

## Baseline & Audit Evidence

- Base `2786d14097` (`origin/goat2`).
- Inferred from code at the base: `crates/goat2-host/src/pen_service.rs` `spawn_managed` started the supervisor only when `node.check_channel().is_ok()`, and a missing folder is `NodeError::NoRecord`. `crates/goat2-host-ws/src/account_http.rs` maps `ControlError::NoNode` to "Pen daemon is not running.". Nothing else starts Pen for a new GOAT 2 install.
- Inferred from Go: `pen/internal/state/state.go` `OpenDir` creates the folder (0700, or a private DACL on Windows) and claims the channel record atomically. It refuses the other channel's default folder and a folder that holds `identity.json` but no record. `pen/internal/cli/up.go` with `--foreground --service --zero-relay-anonymous` makes an identity, founds a one-member mesh and refuses to start on the `left` marker. `goat2-pen leave` keeps the channel record and the `left` marker (`pen/internal/daemon/ops.go` `removeNodeFiles`). mDNS starts only while the direct listener runs (`pen/internal/daemon/mdns.go` `startupMDNS`).

## Decisions

- `goat2_host_peer::pen::should_supervise` decides when the host supervises Pen: a node of this channel, or a fresh install with no channel record and no `identity.json`. It never supervises after `left` or `down`, for another channel's record, for an unreadable record, or for an older node with an identity but no record. The host creates no Pen files itself; `goat2-pen` claims the folder.
- `settle_fresh_install` still runs before any Pen starts. A host run that found no node starts its first Pen only once the setting is stored (off), trying the write again on every loop (`fresh_install_settled`). A failed write therefore starts no Pen, which would otherwise listen on the LAN, either right away (review r1 P1) or after the next host run, when the node already exists and the undecided setting falls back to the `lan` migration default (review r2 P1).
- When the managed Pen turns healthy (its control socket answers a status probe), the service loop is woken so the new node registers `goat2` at once instead of after the 30 s retry (review r1 P2).
- To stay within the `goat2-host-src-lines` ratchet, the Pen service's pure retry logic moved to `crates/goat2-host-peer/src/pen_retry.rs` (re-exported at `goat2_host::pen_service::RaftReconnectPolicy`). The `pen_service` tests share `scratch_host`/`scratch_mesh` helpers.
- Tests inject the supervisor config and spawner (`ManagedPen`), so no test starts a real `goat2-pen` found on PATH or in `~/.local/bin`.

## Verification

- Red first: with the old rule, `a_fresh_install_starts_its_managed_pen_with_lan_off` failed ("did not start its managed goat2-pen"). With the wake removed, `a_managed_pen_turning_healthy_wakes_the_service_at_once` failed. With the settled gate forced open, `a_fresh_install_starts_pen_only_once_its_lan_setting_is_stored` failed (frozen settings file).
- Green: `cargo test -p goat2-host --lib pen_service` 20 passed; `pen_supervisor` 17; `pen_lan` 4; `cargo test -p goat2-host-ws account_http` 9; `cargo test -p goat2-host-peer pen` 4 (the decision test and the 3 moved retry tests).
- Real binary, observed: a `goat2-pen` built from this tree, started the way the supervisor starts it on an absent scratch folder with `GOAT2_PEN_DIRECT=off`, had its socket up in about 0.2 s. The folder was 0700 with channel `release` and the socket 0600. `account.status` returned `{"bound":false,"deleting":false,"uplink":"anonymous"}`, `status` reported direct `off`, no relays and 1 member, and the process held no TCP or UDP sockets.
- `cargo fmt --check`, Linux `cargo clippy --workspace --all-targets --locked -- -D warnings`, `pnpm run check:ratchets` (goat2-host-src-lines 14679 / 14730) and `node scripts/check-discipline.ts` (0 findings) passed.
- Review: Codex gpt-6.1-terra xhigh. Round 1 FAIL (P1 LAN default on a failed settings write, P2 30 s registration lag). Round 2 FAIL (P1 the same LAN default after a host restart, P1 a Windows-invalid temp folder name in the moved test, now numeric and removed on failure). All four are fixed above; the two-round review limit is reached.

NOT RUN: `cargo xwin clippy --target x86_64-pc-windows-msvc` (cargo-xwin and the Windows target are not installed on this lane machine; toolchains are owner-only); a clean macOS or Windows install end to end with the packaged app; the 50-run load proof for the new fake-child test (no idle lane machine; the test waits up to 10 s for the child's proof file before any assertion).
