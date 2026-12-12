# SSH regression and reliability audit (2026-12-12)

Lane: `fix/ssh-regression-audit-hardening`, base `origin/goat2` @ `deb64069d47`.
Scope: the Rust SSH stack in `crates/goat2-host-service/src/ssh/` (Add a machine, host key pin, host prepare,
installer), the fleet updater's SSH runner, and the shared TS SSH failure text (`packages/shared/src/sshFailure.ts`).
The nightly installer feed URL (`resolve_installer_base_url`) belongs to another lane and is not touched here.

## P: findings

| ID | Sev | Where | Finding |
|---|---|---|---|
| F1 | P1 | `ssh/config_hosts.rs:392`, `ssh/pin.rs:471` | `ssh -G` prints every OpenSSH default identity (`~/.ssh/id_rsa`, `id_ecdsa`, `id_ecdsa_sk`, `id_ed25519`, `id_ed25519_sk`, `id_mldsa44_ed25519` on OpenSSH 10.5) when the person configured none. `conf_text` copies all of them into `goat2-hosts/<alias>.conf` as explicit `IdentityFile` lines, which makes them user-provided keys: OpenSSH then logs `no such identity: <path>: No such file or directory` at INFO (on stderr) for each missing one on every connection to the alias. |
| F2 | P1 | `ssh/host_prepare/remote.rs:706-722` (`format_exec_failure`), `:25-62` (exit 255 / scp classification) | Remote command errors keep the local ssh client's notices: the F1 lines, the OpenSSH 10.1+ post-quantum key exchange warning block (`** WARNING: connection is not using a post-quantum key exchange algorithm.` + 2 lines, printed on every connection to an older server), `Warning: Permanently added`, `Pseudo-terminal will not be allocated`. They lead the user-facing text (`remote installer failed (exit 1): no such identity: ...`), and when stderr holds only notices the remote's stdout diagnosis is never shown. `host_key.rs:249` (`first_line`) already skips two of these but not `no such identity`, so a failed sign-in check can name that line as its reason. |
| F3 | P1 | `ssh/host_prepare/remote.rs:602-605` | Provider diagnosis runs in the non-interactive SSH shell with only `~/.local/bin` added. On macOS sshd's PATH is `/usr/bin:/bin:/usr/sbin:/sbin`, so Homebrew-installed CLIs (`/opt/homebrew/bin`, `/usr/local/bin`) and bun-installed ones report "not installed". The fleet runtime probe already adds `$HOME/.local/bin:$HOME/.bun/bin:/usr/local/bin:/opt/homebrew/bin` for remote machines (`service/runtime_install_probe.rs:55`); host prepare should match it. |
| F4 | P2 | `service/fleet_updater/live_backend.rs:446,512` | Fleet updater ssh runs lack `ControlMaster=no`/`ControlPath=none` and `ServerAlive*`: a person's `ControlMaster auto` + `ControlPersist` makes these runs join or create a shared master (stale socket after sleep/network switch hangs until the 45 s connect timeout). Host prepare and Add a machine already pin `ControlPath=none`. |
| F5 | P2 | `ssh/host_prepare.rs:280-320`, `ssh/host_key.rs:120-150` | No Tailscale awareness in the Rust SSH paths: Tailscale SSH "check" mode prints an authentication URL and waits, which reaches the person only as `ssh command ... timed out after 30s` (output of a timed-out child is dropped). Tailscale stopped / logged out / not approved diagnostics exist only in the TS GOAT 1 parity helper (`packages/shared/src/sshFailure.ts:13-18`). Needs incremental stderr capture; follow-up. |
| F6 | P2 | `ssh/host_prepare/checks.rs:374-388` | `format_scp_target` brackets any host containing `:`; `validate_ssh_host_alias` accepts `host:22`, which then reaches ssh as a host name. Add a machine always passes a GOAT alias, so only direct `ssh.host_prepare` callers can hit it. |

Checked without a finding: host alias / user / data dir / version / join code validation and POSIX + PowerShell
quoting (`checks.rs:9-110`, `host_prepare_windows.rs`), `--` before every destination, join code and PEM
redaction plus bounded output (`checks.rs:114-177`), `BatchMode=yes` + key-only + `StrictHostKeyChecking=yes` +
`ControlPath=none` on every host-prepare and Add-a-machine ssh/scp (so no macOS 104-byte socket path limit and no
stale control socket there), `ServerAliveInterval=15`/`CountMax=2`, `kill_on_drop` on every child, include
globbing / depth / cycles (`config_hosts.rs:121-265`), destination parsing with IPv6 and ports
(`destination.rs`), the host key pin's `ssh -G` cross-check (`pin.rs:693-737`).

## B: planned changes (P1 only)

1. F1: `conf_text` writes an `IdentityFile` only when the key, its `.pub` or its `-cert.pub` exists (a `~/`
   path resolved against the home); a path with `%` or `$` tokens or a relative path is kept as written. A missing
   key adds nothing to sign-in but the INFO line, and when none remains ssh falls back to its own defaults quietly.
   A `.pub`-only identity (private key held by an agent) stays.
2. F2: one shared notice filter (`is_ssh_client_notice`) drops exactly those OpenSSH client lines; `format_exec_failure`
   uses the filtered stderr and falls back to stdout when nothing else is left; exit-255 and scp details and
   `host_key::first_line` use the same filter. Auth classification still reads the raw stderr.
3. F3: provider diagnosis prepends `$HOME/.local/bin:$HOME/.bun/bin:/usr/local/bin:/opt/homebrew/bin`.

RED first: unit tests for each, failing on the base (7 of 8; the eighth guards that a remote line which only
mentions a notice is kept): conf text with a scratch home holding one real key, a .pub-only key, a -cert.pub, an
absolute key, token paths and missing defaults; installer failure whose stderr is notices plus a real line;
notices-only stderr with the diagnosis on stdout; exit 255 auth detail, notices-only 255 and scp detail; a failed
sign-in probe whose first stderr line is a notice; and the provider diagnosis run under `/bin/sh` with a cleared
environment, `PATH=/usr/bin:/bin:/usr/sbin:/sbin` and a fake CLI in `~/.bun/bin` (every other CLI is faked in
`~/.local/bin`, so no real program runs).

## A: pre-build review (1 round, GO-with-changes)

- P1 accepted: dropping every listed identity lets ssh fall back to its defaults, which can offer a default key the
  person never listed (with IdentitiesOnly the old conf failed closed). Fixed: when no listed key is on disk the
  lines go only if no unlisted default key exists (`pin.rs` `identity_lines`); otherwise they all stay. Test
  `a_missing_explicit_identity_is_never_swapped_for_a_default_key`.
- P2 noted, not changed: `no such identity: ` is a prefix match (a remote line starting exactly so is dropped);
  `first_line` already skipped every `**` line; `/usr/local/bin` before `/opt/homebrew/bin` mirrors the fleet
  runtime probe and can prefer a stale Intel binary.

## Verification

- RED on base: `cargo test -p goat2-host-service --lib ssh::`: 99 passed, 7 failed (the new tests).
- GREEN: same filter 107 passed, 0 failed (after the A fix); `RUST_TEST_THREADS=4 cargo test -p goat2-host-service`: 614 passed,
  0 failed, 1 ignored.
- `cargo fmt --all --check`: clean. `cargo clippy -p goat2-host-service --all-targets --no-deps -- -D warnings`: clean.
- NOT RUN: a live Add a machine against a real host (OpenSSH notice text and the `ssh -G` default list were read
  from OpenSSH 10.5p1 on this machine); Windows OpenSSH run of the conf filter (`~/` and absolute paths use the same
  rule there); full CI `lane=full`.

## Follow-ups (P2, not in this change)

F4 (fleet updater shared masters), F5 (Tailscale check-mode URL and stopped/logged-out diagnosis in Rust: needs
incremental stderr capture so a timed-out child keeps what it printed), F6 (`host:port` reaching scp as a host).
Existing alias confs written before this change keep their default identity lines until the host is added again;
the F2 filter keeps those lines out of every error meanwhile.
