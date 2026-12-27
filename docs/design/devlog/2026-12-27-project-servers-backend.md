# Project servers: host side

Local development servers that belong to a project and outlive the turn, the thread and the host that started them.
Base: `b647ab1ddf` on `goat2`. Branch: `feat/project-servers-backend`.

## Goal

An agent starts a long-running local server once. It keeps its address, stays on 127.0.0.1, shows why it ended, and stops
when nobody uses it. A person can keep one running. An agent cannot.

## Where it lives

| Part | Place |
|---|---|
| Wire types, five `project_server_*` commands, four settings | `crates/goat2-contracts/src/project_server.rs`, `subscribe/client_frame_project_servers.rs`, `settings.rs` |
| Rows (`<dataDir>/project-servers.sqlite`, WAL) | `crates/goat2-host-store/src/project_servers/` |
| Start, limits, ports, looks, stop | `crates/goat2-host-projects/src/project_servers/` |
| Terminals of servers, their processes and addresses | `crates/goat2-host-terminal/src/terminal/service/server_ops.rs`, `terminal/ports.rs` |
| Tools `server.{start,list,open,logs,restart,stop,stop_all}` | `crates/goat2-host-mcp-catalog/src/catalog/server.json`, `crates/goat2-host-mcp-dispatch/src/mcp/extra_dispatch/server.rs` |

`goat2-host-core` holds the service and passes commands on: 25 lines more than before.

## Decisions

- The person can do all of this from an owner phone too. Reading needs `orchestration:read`, the actions
  `orchestration:operate`, and `keepRunning` also `settings:write`. A temporary web session gets nothing, and the four
  limits stay with the window.
- A server's terminal has no `goat2.thread` label. Everything that cleans up after a thread selects by that label. A record
  with `goat2.role=project_server` is also refused as a thread's terminal, whatever its other labels say.
- `terminal.kill` of herdr-core 0.1.23 does not end a program that left the session (observed with `setsid`). A stop
  therefore looks for the rest itself: processes that inherited `GOAT_SERVER_ID`, and those seen below the
  terminal that still have the same start time. Nothing else is signalled.
- The addresses are checked twice: the command before the start, and the listening sockets of all processes of the server
  every 250 ms until it listens, then every 10 s. If they cannot be read three times in a row, the server is ended.
- The second check covers TCP listeners. A UDP socket that only sends also shows every address as its own, so ending a
  server for one would end healthy servers.
- The project limits who may list, read, restart and stop a server through GOAT. It is no sandbox: the command has the
  rights of any other terminal of this user, and every program on this machine can reach a port on 127.0.0.1.
- A start and a restart run to their end when the caller goes away. A failed one ends whatever it started before its row
  goes. A new host, and one whose start failed, also looks for programs that no row counts
  as running. It tries again until that worked, and for 30 s after a failed start, because herdr-core may be late. While herdr-core is away the
  search goes on for five minutes, which covers its restart, and then waits for the next connection without a timer. A
  running server whose herdr-core is away counts as lost only when none of its processes is left and nothing listens on
  its port.
- A person's `keepRunning` waits for a stop that has begun, and a stop of all servers reads it again before each one.
- The Vault fence is checked again right before the program starts. herdr-core has no call that checks and starts in one
  step, so a fence that is turned on within that call comes too late for this start.
- A server that starts again waits up to two seconds for its port before another program is blamed for it. On macOS a
  restart right after a stop found it still in use in a few of 100 runs.
- On Linux a process counts as ended when its last thread has ended. Its state says ended as soon as the first one has,
  while the others can still hold the port. What it has open is then read from a thread that goes on.
- Without a running server there is no timer. The looks wait for a start, a terminal's end or a change of the projects.
- The deletion of a project is seen through the live list that `Projects` publishes with every commit. A host that ends
  between the deletion and the stop finds the server of a missing project at its next start.
- herdr-core starts programs outside the Vault fence, so no server starts in a folder whose work runs behind it.
- Windows: refused with `not_supported`, because the listening addresses cannot be read there.
- A successful exit of its own is `stopped` with the reason `exited`. Any other end nobody asked for is `crashed`.

## Proofs

Observed on Linux, unless it says otherwise.

- V1, V2, V3 and the deletion of the project: `crates/goat2-host/tests/project_servers.rs`, with real processes, the MCP
  pipeline and the person's commands.
- V3 to V7 and V9: `crates/goat2-host-projects/src/project_servers/tests.rs`. V8: both files.
- Each of 35 protections was taken out in turn, and a test failed each time. Two were not covered at first (the
  inherited marker after a crash before the first look, and a start that goes on without its caller) and got a test.
- macOS: clippy and the tests of the terminal, project server and host suites ran on a Mac (see the pull request for the
  commit). The first run found a database that did not open below the `/var` link and two unused items. Both are fixed.
- NOT RUN: Windows, where servers are refused.
- Against herdr-core 0.1.23 on a socket of its own:
  `GOAT2_HC_SMOKE_BIN=<hc> cargo test -p goat2-host-projects --lib real_hc -- --ignored`.

## Open

- macOS does not tell the environment of its own protected programs, such as `/bin/sleep` (observed). One of those that
  leaves its parent before the first look (250 ms) is not found there. Other programs are.
- The commands act on this machine only. A server on another machine needs a `machine` field and its route.
- A client learns of changes by asking. There is no feed yet.
- The window has no surface yet. `packages/goat2-client` has the calls, and the web lane adds the view. Until then the five
  commands are tracked as #7556 in `scripts/surface-parity.json`.
