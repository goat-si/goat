# Sandbox: host lists, named local ports on Linux, shell rules and self-checks

## Goal

1. A sandboxed program on Linux can reach the local ports its policy names, and no other port, as on macOS.
2. A policy can limit a program to a list of hosts. The launcher enforces it with its own proxy.
3. A policy can carry rules for shell commands. They only ever make a decision stricter.
4. The launcher and the screen cell prove their own confinement before they run anything.

## Baseline & Audit Evidence

Baseline `9c546995834` (`goat2`, 2026-12-25).

- Observed (code): the launcher becomes the program with exec, so no process was left to serve a proxy or forward a port.
- Observed (code): Linux refused `allow_local_ports` on both paths (`linux/bwrap.rs:345`, `linux.rs:372`). The host uses the native
  path, so only a solution for both reaches the product.
- Observed (code): every platform refused network mode `allowlist` (`macos.rs:270`, `linux.rs:439`, `linux/bwrap.rs:396`,
  `windows.rs:307`, `windows_wfp.rs:381`).
- Observed (code): nothing read a shell command before it started.
- Observed (code): native Linux launches could use System V shared memory of the same user's other processes, and a read rule
  for `/dev` (which workflows have) opened `/dev/shm`.
- Observed (code): `goat2-screen-cell --selftest` said it checks the isolation and never applied it.

An independent plan audit found four P1 (Windows enforcement, cell probes that could not fail, the port rule of the proxy, a
self-check nothing called). The plan was changed and the second round passed with no P0 or P1. Its seven smaller findings went
into the build.

## Decisions

### Network helper

1. The launcher forks a small helper before it puts the sandbox up. The helper serves the proxy or forwards the named ports. It
   closes every descriptor but its own, stays in the program's process group and leaves when the program exits. The program
   never sees it as a child. If it dies, the program has no network.
2. Linux, native path: the launcher enters a network namespace of its own, listens there on 127.0.0.1 and ::1 for exactly the
   named ports, and passes the listeners to the helper over a Unix socket. The helper accepts only loopback listeners on
   expected ports. Then all capabilities are dropped, and Landlock and seccomp allow only outgoing TCP to those ports.
3. Linux, Bubblewrap path: Bubblewrap makes the namespace and waits. The helper checks that it is a different one, opens the
   listeners inside and only then releases the program. Bubblewrap takes a closed pipe for a release, so on an error the helper
   kills it first.
4. Where user namespaces are blocked, the launch is refused with the stage `linux_network_namespace`.
5. An empty `loopback_only` list (every port) stays refused on Linux.

### Host lists

1. The proxy takes CONNECT and plain `http://` requests. It checks a random credential, then host and port, then looks the name up
   once, refuses the whole answer if one address is not public or belongs to this machine, and connects to the checked
   address. The name is never looked up twice, which closes DNS rebinding.
2. `*.example.com` stands for names below it. An address counts only if it is listed itself, and a private one cannot be listed.
3. Unusual requests are refused: transfer encodings, two lengths, folded lines, bare CR or LF, a space before a colon.
4. A list without a running proxy opens nothing (macOS) or is refused (Linux and Windows planners).

### Shell rules

1. The parser is written by hand for a strict subset of the shell language and adds no dependency. What it does not understand
   is `unresolved`, which asks by default. It never guesses.
2. It sees lists, pipes, subshells, groups, conditions, loops, substitutions, redirections, here-documents and scripts given to
   `sh -c`. Every argument of a wrapper such as `env`, `xargs` or `find` is judged as a program.
3. A rule can say `ask` or `deny`. `allow` does not load. The result is the stricter of the caller's decision and the rules.
4. An approval holds for one exact command (hash of program, name and arguments) and never overrides `deny`.
5. The operating system's sandbox stays the boundary: the rules cannot see into other interpreters (`python -c`).

### Self-checks

1. Every native launch tries a forbidden connection and new shared memory, and checks that no descriptor would reach the program.
   Only the exact refusal of the sandbox counts. A gap refuses the launch.
2. `goat2-sandbox-exec --self-check` does more on request: it also tries a server and shared memory of both kinds that the
   checking process made. It works with `--use-bwrap` too.
3. The cell probes in `isolation::apply`, so no start can skip it. On macOS the limit on open files now comes after the probes,
   because with no free descriptor every socket fails, sandbox or not.
4. Windows: the cell reads back its token, job, mitigations, environment and inheritable handles.

## Behaviour that changed for existing policies

- Native Linux launches refuse System V shared memory calls, except inside Bubblewrap's own IPC namespace.
- A read rule for `/dev` on native Linux covers its entries without `shm` and `mqueue`, so listing `/dev` itself fails.
- Tests that asserted the old refusals of named ports and host lists now assert the new behaviour.

## Proofs

Base sources with the new tests (macOS):

| Test | Base | Now |
|---|---|---|
| `egress_broker` | 3 of 5 fail | 5 pass |
| `self_check` | 1 of 2 fails | 2 pass |
| `shell_policy` (launcher) | 2 of 2 fail | 2 pass |
| `hardening` cell self-test | fails | passes |

`named_local_ports...` passes on the macOS base, where the feature existed. The Linux tests of the old refusal were changed.

Measured on an Apple silicon Mac, development build:

| Start | Before | After |
|---|---|---|
| Launcher, network `deny`, median of 150 | 23.75 ms | 23.99 ms |
| Launcher, network `allowlist`, median of 150 | refused | 25.77 ms |
| Screen cell, hello to ready, median of 200 | 13.41 ms | 13.47 ms |

- macOS (observed, `ead71a7699`): `cargo test -p goat2-sandbox -p goat2-screen-cell -p goat2-host-projects` exit 0. Clippy with
  `-D warnings` clean for both crates. With `GOAT2_LIVE_EGRESS=1` a listed public host answered over HTTPS and HTTP.
- Linux 6.12 x86-64 (reported by a verification thread, `9e41ea90de`): `goat2-sandbox` 243 passed, 0 failed. Clippy clean.
  `goat2-host-projects` sandbox tests 16 passed. With Bubblewrap 0.9.0: `egress_broker` 5, `self_check` 4 and `shell_policy` 2
  passed, also with the switches that forbid skipping. `--self-check --use-bwrap` passed 20 of 20.
- The first Linux run found a false alarm: a non-blocking connection to a closed local port first answers `in progress`. The
  probe now waits for the real answer. No escape was seen, and the checking server counted no connection.

## Repository gates

The caps in `scripts/ratchets.json` are unchanged and `crates/goat2-host-core` is untouched. Two allowlists got entries:

- `spawn-guard-allowlist.ts`: one socket pair of the Linux helper. The list says that caps only go down, so this is an
  exception. The launcher has one thread and Linux makes the pair close-on-exec in one call. The crate is in layer 0 and cannot
  use the shared spawn guard.
- `os-side-effect-allowlist.ts`: the unspecified address of a datagram socket that never sends, and two program names in a word
  table.

## Open

- **Windows does not enforce host lists yet.** No launcher in the repository starts a program in an AppContainer with the network
  filter, and an AppContainer needs an exemption to reach loopback. The proxy and the filter plan for its port exist and are
  tested as plans. A raw list stays refused.
- No host setting produces a host list or shell rules yet.
- The proxy checks the name in the request, not the one in the TLS handshake. On a shared CDN a listed host can answer for another.
- Native Linux `proxy_only` with a Unix socket cannot keep the program from the user's other Unix sockets (also before this work).
- With `--use-bwrap` a helper that fails after the start is not visible on the status descriptor. The program has no network then.
- In a private network the limit on processes counts the new user namespace only.
- The descriptor checks look at numbers 3 to 1023. All higher ones are closed before, but not looked at again.

NOT RUN: any Windows build, test or live check of this change on a Windows machine.
NOT RUN: Linux on aarch64.
NOT RUN: macOS versions other than the one of the development machine.
NOT RUN: the live internet test on Linux.

