# pen

> **Pen 2, GOAT 2's own copy of Pen** (owner decision 2026-11-29, `docs/DECISIONS.md`), imported from GOAT v1
> `apps/pen` @ `916b5ccc1b2` (`docs/PROVENANCE.md`) and since ported from Go to Rust (see Code). It never mixes with v1 Pen on one machine: binary `goat2-pen`, ssh aliases `goat2-pen-<name>`,
> state `~/.goat2/pen` (`GOAT2_PEN_HOME`), `~/.ssh/goat2-pen`, services `si.goat.goat2.pen` / `goat2-pen.service` /
> task `goat2-pen-<user>-<hash>`, every `PEN_*` variable read as `GOAT2_PEN_*`, protocol names `goat2-pen/1`,
> `goat2-pen-mesh/1`, `goat2-pen-svc/1`, invites `goat2pen1_`, download relay `goat2-pen-relay.pos090001.workers.dev`.
> The Dev program `goat2-dev-pen-rust` (`cargo build -p goat2-pen-cli --bin goat2-dev-pen-rust`) is the GOAT 2 (Dev)
> node: `~/.goat2-dev/pen`, aliases `goat2-dev-pen-<name>`, `~/.ssh/goat2-dev-pen`, `si.goat.goat2.dev.pen`, `goat2-dev-pen.service`. `--login`
> and `goat2-pen login` sign in through the GOAT login service (`https://auth.trygoat.ai`); `--login-url` or `GOAT2_PEN_LOGIN` names another.
> Never run the bare `pen` for Pen 2, which is v1 Pen.
> Each state folder records its channel in a `channel` file; a node folder without one is taken over only as the
> build's own default folder (`~/.goat2/pen` or `~/.goat2-dev/pen`), and neither build opens the other's default.
> A Dev build reads every setting as `GOAT2_DEV_PEN_*` instead of `GOAT2_PEN_*` and signs under its own protocol
> tag (`goat2-dev-pen/1`), so a Dev node made by an earlier, unreleased build of this branch is not carried over:
> start the Dev node afresh (`goat2-dev-pen-rust up` or `join`).

`pen` gives each machine a key-derived name and an end-to-end encrypted byte pipe to every other member of its mesh,
through relays that see only ciphertext. The wire rules are in [CONTRACT.md](protocol/CONTRACT.md).

## Install

`goat2-pen` ships with GOAT 2. Get it with the desktop app from
[trygoat.ai/download](https://trygoat.ai/download/), or, on a machine without a screen, with the GOAT 2
server installer from [goat-si/goat2-releases](https://github.com/goat-si/goat2-releases). That installer checks the
signed release, installs `goat2-host` with its own `goat2-pen`, and adds a `goat2-pen` launcher beside `goat2-host`
(`~/.local/bin`; Windows `%LOCALAPPDATA%\goat2-host\bin`) unless another Pen 2 install already owns that name. It
installs the Stable channel; add `--channel nightly` (Windows `-Channel nightly`) for Nightly:

```sh
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.sh | sh                           # install only
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.sh | sh -s -- --join <token>   # install and join by invite
```

On Windows, in PowerShell:

```powershell
iwr -useb https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.ps1 -OutFile install-goat2-server.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\install-goat2-server.ps1 -Join <token>
```

By default the installer also registers and starts `goat2-host` as a service; add `--no-service` (Windows `-NoService`)
to only install the files, and `--join` / `-Join` joins this node by invite. Add `~/.local/bin` (Windows
`%LOCALAPPDATA%\goat2-host\bin`) to PATH if the installer says it is missing. Then `goat2-pen login` signs in with Google
and `goat2-pen up` starts a new mesh (below).

`pen/scripts/build.sh` also writes a Pen-only installer (`install.sh`, `install.ps1` and `dl/<version>/`, with
`--join`, `--login`, `--up`, `--name` and `--relay`) for the Pen 2 download relay
`https://goat2-pen-relay.pos090001.workers.dev`. That relay is deployed outside this repository and not by the
release workflow, so its installer can be older than the current release: on 2027-01-02 it still installed
`0.1.0-nightly.20261218.1`. The install lines that `goat2-pen invite` and the desktop
app's invite print are built on that relay. To give the invitee a current build, send the token and the server installer
line above. See what the relay installs with:

```sh
curl -fsSL https://goat2-pen-relay.pos090001.workers.dev/install.sh | grep '^VERSION='
```

## Mesh owner

When founding a new mesh, pass `--owner <name>` to set the mesh owner metadata:

```sh
goat2-pen up --owner <name>
```

`goat2-pen login --owner <name>` also accepts `--owner` when founding a new mesh. The flag is rejected when joining an existing mesh or when a mesh already exists locally.

Owner metadata is stored in a Pen 2 (`v: 2`) signed `"owner"` record (1–64 Unicode characters, excluding control, format, and line/paragraph separator characters). Concurrent updates resolve by `(lamport, updatedAt, signerNodeId)`, and shared-epoch singleton compaction keeps only the winning `owner` record across the mesh within its signer lineage's 160-record ordinary cap.

## Join a machine

On a member: `goat2-pen invite` prints a single-use token with install lines for the relay's installer (see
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
for 15 minutes, and for longer when repeated). `goat2-pen account unbind` turns Google sign-in off for the mesh, and `goat2-pen logout` removes this machine from the
account's list without leaving the mesh. The login service is trusted to say which Google account a machine belongs to;
lock mode means a member decides instead.

## Dashboard

`goat2-pen dashboard` opens a management page served by the running node on 127.0.0.1: members, relays, pending approvals,
invites and recent mesh records. Its link works once, within 10 minutes, and only on this machine; run the command again
for a new one. Approving a request there takes the full fingerprint read on the new machine's terminal, and revoking takes
the member's name. `goat2-pen dashboard --stop` closes the page and ends every session.

## Running without a service

`goat2-pen up`, `goat2-pen join` and `goat2-pen login` install a systemd user service, a launchd agent or a Windows logon task where they can. With
`--no-service`, or where none of them works, the daemon runs detached, so ending the shell or command that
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

The repository has two relays. `goat2-pen relay serve` (`crates/goat2-pen-relay`) is the full one: the multiplexed tunnel,
entitlements, metering and webhooks are behind its flags. `infra/pen-relay` is a Cloudflare Worker that serves `/v1` only,
can stand by for another relay and can host the Pen-only installer. To run your own:

```sh
goat2-pen relay serve --listen <public-ip>:443 --autocert <host> --cache ~/goat2-pen-relay/acme
```

`--autocert` gets a Let's Encrypt certificate for `<host>` over TLS-ALPN on port 443 (an sslip.io name of the public IP
works without DNS). `install/goat2-pen-relay.service` runs it as a hardened system service; it reads
`/etc/goat2-pen-relay.env` and, as shipped, does not start without entitlement keys (the comment at its top lists the
settings). Behind a TLS terminator use
`--plain --public-origin wss://<host>`. `goat2-pen relay check <url>` checks any relay end to end and fails when its
certificate expires within 14 days.

## Code

The node, the relay and the command line are the Rust crates `crates/goat2-pen-*`, built as `goat2-pen-rust`
(`cargo build -p goat2-pen-cli --bin goat2-pen-rust`). Releases ship it under that name and as `goat2-pen`, the command in
this guide. The phone's client is `crates/goat2-mobile-transport` through `crates/goat2-client-ffi`. Tests need no other
language: `cargo test -p goat2-pen-cli -p goat2-pen-node -p goat2-pen-relay -p goat2-pen-net`.

This folder holds what those crates and the installers are checked against:

- `protocol/`: the contract and its vectors. `conformance-vectors/`: frozen vectors and state folders.
- `install/`: the Pen-only installers and the relay's systemd unit. `scripts/build.sh` publishes a release for the download
  relay. It needs the release's own binaries and signing key (the comment at its top names the variables).

GOAT shipped a Go node from this folder until Phase 4c. Comments that cite `pen/internal/...` mean that code, in the repository
history at `7ec6721dc39cb0ce1a1beba62518e0583594abd4`.

On a relay that offers the multiplexed tunnel (contract "Multiplexed tunnel (v2)"), the phone's relay sessions share
one `/v2/tunnel/<nodeId>` socket per relay, node and channel instead of a socket each. The phone learns it without
slowing a dial: the first dial to a relay takes its own socket and starts one background probe (a tunnel whose ping
must be answered). A relay that refuses it (404 without `relay serve --enable-v2-tunnel`) is probed again after an hour.
