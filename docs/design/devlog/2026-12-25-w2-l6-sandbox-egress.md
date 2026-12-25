# Sandbox: host lists, named local ports on Linux, shell rules and self-checks

## Goal

1. A sandboxed program on Linux can connect to the local ports its policy names, and to no other port.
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
   never sees it as a child. If it dies, the program has no network on Linux. On macOS the sandbox still opens the port the
   proxy had, so another local program that takes this port could then be reached.
2. Linux, native path: the launcher enters a network namespace of its own, listens there on 127.0.0.1 and ::1 for exactly the
   named ports, and passes the listeners to the helper over a Unix socket. The helper accepts only loopback listeners on
   expected ports. Then all capabilities are dropped, and Landlock and seccomp allow only outgoing TCP to those ports.
3. Linux, Bubblewrap path: Bubblewrap makes the namespace and waits. The helper checks that it is a different one, opens the
   listeners inside and only then releases the program. Bubblewrap takes a closed pipe for a release, so on an error the helper
   kills it first.
4. The forwarder accepts first and then connects to the same loopback address, or to the other one if nothing listens there.
   So "localhost" works for a server that listens only on 127.0.0.1. A named port without a server looks open and closes at
   once.
5. Where user namespaces are blocked, the launch is refused with the stage `linux_network_namespace`.
6. An empty `loopback_only` list (every port) stays refused on Linux.

### Host lists

1. The proxy takes CONNECT and plain `http://` requests. It checks a random credential, then host and port, then looks the name up
   once, refuses the whole answer if one address is not public or belongs to this machine, and connects to the checked
   address. The name is never looked up twice, which closes DNS rebinding.
2. `*.example.com` stands for names below it. An address counts only if it is listed itself, and a private one cannot be listed.
3. Unusual requests are refused: transfer encodings, two lengths, folded lines, bare CR or LF, a space before a colon.
4. 128 connections can be open at once and 16 more can be waiting. Further ones queue, and a request that finds no place in
   30 seconds gets status 503.
5. A list without a running proxy opens nothing (macOS) or is refused (Linux and Windows planners).

### Shell rules

1. The parser is written by hand for a strict subset of the shell language and adds no dependency. What it does not
   understand, or what bash, dash and zsh read differently, is "unresolved", which asks by default.
2. It sees lists, pipes, subshells, groups, conditions, loops, substitutions, redirections, here-documents and scripts given to
   `sh -c`. Behind a wrapper it knows, such as `env`, `xargs` or `find`, every argument is judged as a program, and an
   option that holds a command in the same word is unresolved.
3. A rule can say `ask` or `deny`. `allow` does not load. The result is the stricter of the caller's decision and the rules.
4. An approval holds for one exact command (hash of program, name and arguments) and never overrides `deny`.
5. A rule with an absolute path also asks when a script uses the file's plain name, because only the running shell knows which
   file that is.
6. Names are compared as file systems of Macs do, without letter case. A redirection target is compared as written and with
   the links that exist when the script is judged. Links, copies and renames the script makes itself, hard links and a second
   mount of the same folder stay out of sight. Following a path can wait for a network drive that does not answer.
7. Programs that hand text to another shell or read commands from their input (`ssh`, `su`, `watch`, `expect`) always ask.
8. The operating system's sandbox stays the boundary. The rules cannot see what a program starts by itself: `python -c`, `make`,
   a git alias, an editor, a script file, or a wrapper that is not in the list.
9. Only the launcher applies the rules. The functions that put a sandbox up refuse a policy that still has them.

### Self-checks

1. Every native launch tries a forbidden connection and new shared memory, and checks that no descriptor would reach the program.
   Only the refusals the sandbox gives count. A gap refuses the launch.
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

Measured on an Apple silicon Mac, development build of `ead71a7699`:

| Start | Before | After |
|---|---|---|
| Launcher, network `deny`, median of 150 | 23.75 ms | 23.99 ms |
| Launcher, network `allowlist`, median of 150 | refused | 25.77 ms |
| Screen cell, hello to ready, median of 200 | 13.41 ms | 13.47 ms |

- macOS (observed): `cargo test -p goat2-sandbox -p goat2-screen-cell` exit 0 and clippy with `-D warnings` clean for both
  crates on every reviewed head. `goat2-host-projects` passed 164 tests at `ead71a7699`. With `GOAT2_LIVE_EGRESS=1` a listed
  public host answered over HTTPS and HTTP.
- Linux 6.12 x86-64 (reported by a verification thread, `fb18c46c74`): both crates 481 passed, 0 failed, 2 ignored (helpers other
  tests start). Clippy clean. With Bubblewrap 0.9.0 and the switches that forbid skipping, `egress_broker` passed 6 with the live
  request, `self_check` 4 and `shell_policy` 2. 2,943 random scripts passed the shell rules and did nothing forbidden in
  bash 5.2 and dash 0.5.12. `goat2-host-projects` sandbox tests passed 16 at `be97545d6f`. On the base sources 7 of the new
  tests fail there.
- `--self-check --use-bwrap` passed 20 of 20 at `9e41ea90de`.
- The live test sometimes failed on that Linux machine because a plain HTTP request got no answer. Plain sockets without the
  sandbox showed the same: after a quiet time the first request to each address on port 80 was acknowledged and never answered,
  while later connections worked. That is the likely cause, and the test now repeats the request. The last failure, at
  `fb18c46c74`, was not traced, and a quiet time of 4 minutes did not bring it back. 37 reruns passed.
- The first Linux run found a false alarm: a non-blocking connection to a closed local port first answers `in progress`. The
  probe now waits for the real answer. No escape was seen, and the checking server counted no connection.

## Code review

An independent review of `e7056d1092` found 7 P0, 2 P1, 5 P2 and 4 P3. All P0 were in the shell rules: scripts that a shell
read in another way than the parser, so that a denied command ran without a finding. No host setting uses the rules yet. The
network, proxy and descriptor parts had no P0. All 18 findings were fixed, except that
two limits are only documented (programs that start others by themselves, and the port of a dead proxy on macOS):

- The parser now refuses joined lines except between blanks, unusual end marks, words after `&>`, braces as arguments,
  subscripts after any parameter, and comments or quoted text in here-documents within substitutions.
- Builtins that compute numbers take plain numbers only, because zsh runs a command inside a subscript there.
- `localhost` reaches servers on 127.0.0.1 on Linux, and the proxy lets connections wait where it dropped them.
- `tests/shell_differential.rs` runs scripts in the shells of the machine and compares: about 100 written ones, an assignment
  to every variable a shell knows, and random changes to harmless scripts. A long run on macOS changed 15,000 scripts. 3,105
  passed the rules, and none of them ran the denied command in sh, bash 3.2, dash or zsh 5.9.

The second round (`eda1dfd831`) closed all of these and found 5 more P0 in the shell rules, 3 P2 and 3 P3. Again nothing in the
network, proxy or descriptor parts was P0 or P1. The fixes:

- bash 3.2 expands the file after `>&` twice, so only numbers are read there.
- Macs run `ENV` as `env` and take "ſ" for "s", so names are folded before any comparison.
- `xargs` and `find` can fill in the program of a wrapper or shell behind them. Such a command asks.
- An escape can spell the percent sign of a `printf` format.
- The self-check no longer fails for `loopback_only` with every port open on macOS.
- Found while fixing: zsh runs `=(command)` inside a parameter's default text. Only a short list of characters is read there.

The third round (`66a8354ad2`) found 3 P0 in the shell rules, 1 P2 and 5 P3:

- Paths such as `/.nofollow/...` on macOS and `/proc/self/cwd` on Linux lead past a redirection rule. They ask now, and so do
  programs named that way: `/proc/self/exe` is the shell itself.
- `xargs -inum` chooses a placeholder, where `find -inum` is a harmless test. The two are told apart now.
- A Clippy error in code that only Linux compiles was fixed, and `find .` no longer asks.

The fourth round (`be97545d6f`) found 3 P0, all in how a redirection target is followed: the names of the standard streams
were trusted before links were followed, `/proc` was missed when a link led there, and Linux can open a file that was opened
for reading again for writing. Paths are now walked one name and one link at a time (`shell_policy/paths.rs`), and a step
that is not certain makes the target unknown.

The fifth round (`223044de5e`) found 2 P0 in the same place: a target that was only partly known passed as a standard stream,
and `..` behind the data volume of a Mac leads elsewhere than its text says. Both are unknown now. The random test had no
way to find them, so it now also builds redirections with links, variables and folder names, and watches the whole guarded
folder.

The sixth round (`fb18c46c74`) passed with no P0, P1 or P2. Besides new scripts it let macOS resolve 82,288 random paths that lead
into a guarded folder and compared the result with the verdict: none was allowed. Its one P3 (`TMPPREFIX`, which moves
temporary files of zsh) was fixed after the review.

## Repository gates

The caps in `scripts/ratchets.json` are unchanged and `crates/goat2-host-core` is untouched. Two allowlists got entries:

- `spawn-guard-allowlist.ts`: one socket pair of the Linux helper. The list says that caps only go down, so this is an
  exception. The launcher has one thread and Linux makes the pair close-on-exec in one call. The crate is in layer 0 and cannot
  use the shared spawn guard.
- `os-side-effect-allowlist.ts`: the unspecified address of a datagram socket that never sends, and three program names in a word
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

