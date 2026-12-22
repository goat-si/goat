# pen

> **Pen 2, GOAT 2's own copy of Pen** (owner decision 2026-11-29, `docs/DECISIONS.md`), imported from GOAT v1
> `apps/pen` @ `916b5ccc1b2` (`docs/PROVENANCE.md`). It never mixes with v1 Pen on one machine: binary `goat2-pen`, ssh aliases `goat2-pen-<name>`,
> state `~/.goat2/pen` (`GOAT2_PEN_HOME`), `~/.ssh/goat2-pen`, services `si.goat.goat2.pen` / `goat2-pen.service` /
> task `goat2-pen-<user>-<hash>`, every `PEN_*` variable read as `GOAT2_PEN_*`, protocol names `goat2-pen/1`,
> `goat2-pen-mesh/1`, `goat2-pen-svc/1`, invites `goat2pen1_`, download relay `goat2-pen-relay.pos090001.workers.dev`.
> A build linked with `-X .../internal/state.Channel=dev` (`GOAT2_PEN_CHANNEL=dev GOAT2_PEN_PUBLIC=<own folder> scripts/build.sh`) is the GOAT 2 (Dev)
> node `goat2-dev-pen`: `~/.goat2-dev/pen`, aliases `goat2-dev-pen-<name>`, `~/.ssh/goat2-dev-pen`, `si.goat.goat2.dev.pen`, `goat2-dev-pen.service`. `--login`
> and `goat2-pen login` sign in through the GOAT login service (`https://auth.trygoat.ai`); `--login-url` or `GOAT2_PEN_LOGIN` names another.
> Below, v1's text with its commands renamed `goat2-pen`; never run the bare `pen` for Pen 2, which is v1 Pen.
> Each state folder records its channel in a `channel` file; a node folder without one is taken over only as the
> build's own default folder (`~/.goat2/pen` or `~/.goat2-dev/pen`), and neither build opens the other's default.
> A Dev build reads every setting as `GOAT2_DEV_PEN_*` instead of `GOAT2_PEN_*` and signs under its own protocol
> tag (`goat2-dev-pen/1`), so a Dev node made by an earlier, unreleased build of this branch is not carried over:
> start the Dev node afresh (`goat2-dev-pen up` or `join`).

`pen` gives each machine a key-derived name and an end-to-end encrypted byte pipe to every other member of its mesh,
through relays that see only ciphertext. The wire rules are in [CONTRACT.md](protocol/CONTRACT.md).

## Install

`goat2-pen` ships with GOAT 2. Get it with the desktop app from
[trygoat.ai/goat2-download](https://trygoat.ai/goat2-download/), or, on a machine without a screen, with the GOAT 2
server installer from [goat-si/goat2-releases](https://github.com/goat-si/goat2-releases). That installer checks the
signed release, installs `goat2-host` with its own `goat2-pen`, and adds a `goat2-pen` launcher beside `goat2-host`
(`~/.local/bin`; Windows `%LOCALAPPDATA%\goat2-host\bin`) unless another Pen 2 install already owns that name. Only
the Nightly channel is published so far, so name it:

```sh
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.sh | sh -s -- --channel nightly                  # install only
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.sh | sh -s -- --channel nightly --join <token>   # install and join by invite
```

On Windows, in PowerShell:

```powershell
iwr -useb https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.ps1 -OutFile install-goat2-server.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\install-goat2-server.ps1 -Channel nightly -Join <token>
```

By default the installer also registers and starts `goat2-host` as a service; add `--no-service` (Windows `-NoService`)
to only install the files, and `--join` / `-Join` joins this node by invite. Add `~/.local/bin` (Windows
`%LOCALAPPDATA%\goat2-host\bin`) to PATH if the installer says it is missing. Then `goat2-pen login` signs in with Google
and `goat2-pen up` starts a new mesh (below).

`pen/scripts/build.sh` also writes a Pen-only installer (`install.sh`, `install.ps1` and `dl/<version>/`, with
`--join`, `--login`, `--up`, `--name` and `--relay`) for the Pen 2 download relay
`https://goat2-pen-relay.pos090001.workers.dev`. That relay is deployed outside this repository and does not serve the
installer yet: on 2026-12-17 it answered `/healthz` but 404 for `/install.sh`, `/install.ps1` and `/dl/`
(goat-si/goat#5553). The install lines that `goat2-pen invite` and the desktop app's invite print are built on that
relay, so until it answers, send the invitee the token and the server installer line above. Check the relay with:

```sh
curl -fsSI https://goat2-pen-relay.pos090001.workers.dev/install.sh   # HTTP 200 once the installer is deployed
```

## Mesh owner

When founding a new mesh, pass `--owner <name>` to set the mesh owner metadata:

```sh
goat2-pen up --owner <name>
```

`goat2-pen login --owner <name>` also accepts `--owner` when founding a new mesh. The flag is rejected when joining an existing mesh or when a mesh already exists locally.

Owner metadata is stored in a Pen 2 (`v: 2`) signed `"owner"` record (1–64 Unicode characters, excluding control, format, and line/paragraph separator characters). Concurrent updates resolve by `(lamport, updatedAt, signerNodeId)`, and shared-epoch singleton compaction keeps only the winning `owner` record across the mesh within its signer lineage's 160-record ordinary cap.

## Join a machine

On a member: `goat2-pen invite` prints a single-use token with relay install lines that need the relay installer (see
Install); `goat2-pen invite --auto` prints only the token. On the new machine, run `goat2-pen join <token>` when it
already has `goat2-pen`, or the GOAT 2 server installer line above with `--join <token>` (Windows `-Join <token>`).

`goat2-pen ls` lists members, `goat2-pen revoke <member>` removes one, `goat2-pen leave` removes this machine.

## Sign in with Google

Run `goat2-pen login` on a machine with `goat2-pen` (see Install). It prints a code: open the address it shows, type the code and sign in with
Google. The first machine of an account founds a mesh and binds it to that account; later machines see the account's
mesh and its members, confirm, and join without an invite. `goat2-pen ls` marks each member admitted this way and announces
it for 7 days.

`goat2-pen lock on` makes every new machine wait: its `goat2-pen login` names the member that queued it and prints its fingerprint,
and you admit it there with `goat2-pen approve '<fingerprint>'` (`goat2-pen approve` alone lists requests, `goat2-pen deny` refuses one
for 24 hours). `goat2-pen account unbind` turns Google sign-in off for the mesh, and `goat2-pen logout` removes this machine from the
account's list without leaving the mesh. The login service is trusted to say which Google account a machine belongs to;
lock mode means a member decides instead.

## Dashboard

`goat2-pen dashboard` opens a management page served by the running node on 127.0.0.1: members, relays, pending approvals,
invites and recent mesh records. Its link works once, within 10 minutes, and only on this machine; run the command again
for a new one. Approving a request there takes the full fingerprint read on the new machine's terminal, and revoking takes
the member's name. `goat2-pen dashboard --stop` closes the page and ends every session.

## Running without a service

`goat2-pen up`, `goat2-pen join` and `goat2-pen login` install a systemd user service or a launchd agent where they can. With
`--no-service`, or where neither exists, the daemon runs detached and owned by PID 1, so ending the shell or command that
started it does not stop it. It does not come back after a reboot; run `goat2-pen up` again, or use the service. Where no
service manager answered, `goat2-pen up` says so on stderr with the command to run at startup as the same user; under systemd
with lingering off it prints the `loginctl enable-linger` line.

## SSH and GOAT

`goat2-pen ssh-config --install` writes `~/.ssh/goat2-pen/config` (one `Host goat2-pen-<name>` per member with `ProxyCommand goat2-pen pipe %n 22`,
the member's login user and its signed host keys) and puts an `Include` for it first in `~/.ssh/config`. The daemon keeps it
current as members join. `goat2-pen ssh-config --uninstall` removes both. Each host keeps its first connection open for 10 minutes
(`ControlMaster`), so a repeat `ssh` skips the relay and key exchange round trips; `ssh -o ControlPath=none` opens a fresh one.

Only the daemon of your own node, the one in the default state folder, writes to `~/.ssh`. A node on another
`GOAT2_PEN_HOME` keeps its `known_hosts` in `<state folder>/ssh`, or in `GOAT2_PEN_SSH_DIR` when that is set. You can still
run `ssh-config --install` for such a node when its state folder is a lasting one: it writes `~/.ssh` once, and you run it
again after a machine joins. From a state folder in a temporary folder it refuses (`protocol/CONTRACT.md`, "State folder").

## Relays

A node keeps an uplink on every relay in its list (`goat2-pen relay ls|add|rm`, or `goat2-pen up --relay a --relay b`); dials race all
of them and use the first whose node answers the handshake. Invites carry the inviter's list. A machine installed with
`install.sh` gets every relay the release lists; `--relay` (repeatable) replaces that list. `goat2-pen relay download` shows the
relay invites name for `install.sh`.

`GOAT2_PEN_TRACE=1 goat2-pen pipe|forward ...` prints each stage of the relay race to stderr (socket, answer, winner, first byte, with
milliseconds since the dial started); `GOAT2_PEN_RELAYS="<url> <url>"` pins the relays those two commands use.

`goat2-pen relay serve` runs a relay that speaks the same contract as `infra/pen-relay`:

```sh
goat2-pen relay serve --listen <public-ip>:443 --autocert <host> --cache ~/goat2-pen-relay/acme
```

`--autocert` gets a Let's Encrypt certificate for `<host>` over TLS-ALPN on port 443 (an sslip.io name of the public IP
works without DNS). `install/goat2-pen-relay.service` runs it as a hardened system service. Behind a TLS terminator use
`--plain --public-origin wss://<host>`. `goat2-pen relay check <url>` checks any relay end to end and fails when its
certificate expires within 14 days.

## Build

`scripts/build.sh <version> <download relay URL> [extra relay URL]...` cross-compiles the binaries into
`infra/pen-relay/public/dl/<version>/` with `SHA256SUMS`, `NOTICE` and `install.sh`; deploying the Worker serves them.
Releases pass the Worker, then the Seoul relay:
`scripts/build.sh <version> https://goat2-pen-relay.pos090001.workers.dev`. `go test ./...` runs the tests;
`scripts/threenode.sh` checks three nodes end to end against local relays.

## Relay test mode

`internal/relaytest/cmd/relaytest` is a local relay; with `-members N` (up to 304) it also runs N fake devices, members
of one signed mesh with their own keys and uplinks, that only answer: mesh sync, and service streams (piped raw to the
address `-service-map` names, one `<nodeId|#i|*> <host:port or /unix/path>` per line, where `#i` is the i-th fake member and
`-members-out FILE` lists `<i> <nodeId>` before `members_ready`; or ended). `-home-out DIR` writes
the state folder of a node under test admitted in that mesh, and `-events FILE` one flushed JSON line per relay and
fake-member event (`ts_ms` from one monotonic clock; `members_ready` once every fake uplink is up; `summary` last, on
SIGINT, SIGTERM or SIGHUP, after an `aborted` line when the fleet never came up):

```sh
go build -o relaytest ./internal/relaytest/cmd/relaytest && go build -o goat2-pen .
./relaytest -members 200 -home-out "$PWD/box" -name box -events "$PWD/events.jsonl" &   # prints url, then mesh/observed
GOAT2_PEN_HOME="$PWD/box" GOAT2_PEN_SERVICE=none GOAT2_PEN_HOSTKEYS=none GOAT2_PEN_SSH_DIR="$PWD/box/ssh" ./goat2-pen up
```

## Phone client

The phone's Pen client is Rust: `crates/goat2-mobile-transport` (transport and services) through
`crates/goat2-client-ffi` and the app's `goat-pen-rs` module. The Go phone bindings that used to live here (`mobile`,
bound with gomobile) were deleted in mobile Pen L3-B. `internal/phoneoracle` is the Go reference phone the Rust
transport is checked against: the phone identity, direct-hint rules, account phone admission, device sign-in, offline
trust and sleep envelopes, a reference dialer, and the responder the Rust interop tests start (`internal/interoptest`).

On a relay that offers the multiplexed tunnel (contract "Multiplexed tunnel (v2)"), the phone's relay sessions share
one `/v2/tunnel/<nodeId>` socket per relay, node and channel instead of a socket each. The phone learns it without
slowing a dial: the first dial to a relay takes its own socket and starts one background probe (a tunnel whose ping
must be answered); a relay that refuses it (404 while `relayserver.Server.EnableV2Tunnel` is off, the default) is
probed again after an hour. `RetireTunnels` makes the open tunnels take no new session after a network change.
