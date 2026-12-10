# P4 Sandbox Linux: escape proofs and honest memory limits

## Goal
On Linux, a sandboxed agent command cannot write outside its write roots by any route, cannot be
handed a write root that reaches the user's home secrets, and never runs unsandboxed when a kernel
primitive is refused. Per-agent memory limits never claim "off" when the user asked for a limit the
host cannot apply.

## Baseline & Audit Evidence
Baseline `origin/goat2` f48419252f (2026-12-10). Audit machine: Linux 6.12, Landlock ABI 6, cgroup v2
with the memory controller, `busctl` installed, no systemd user session.

- Inferred from code, confirmed by a failing launcher test (observed): `crates/goat2-sandbox/src/unix_paths.rs`
  `is_forbidden_write_root` matched the home only exactly, so a write root containing the home
  (`HOME=<tmp>/users/bob`, root `<tmp>/users`) ran the program and granted write to `~/.ssh` and
  `~/.goat2`; `~/.ssh` and `~/.goat2` themselves were accepted as write roots.
- Inferred from code, confirmed by failing unit tests (observed): `crates/goat2-engine-api/src/agent_memory_limit.rs`
  mapped an invalid `GOAT2_AGENT_MEMORY_MAX`/`HIGH` to `Disabled`; host diagnostics then logged
  "per-agent memory limits are off" at info and agents were not counted in `fell_back`. Byte sizes
  of a few bytes or kilobytes were accepted, which would OOM-kill or throttle every agent at start.
- Observed already holding on the real kernel (new tests, no code change needed): `..`, planted and
  in-sandbox symlinks, hard links, renames in and out, truncation, plain `/tmp`; refused Landlock,
  `no_new_privs` or seccomp stop the launch; network `deny` blocks TCP and UDP to loopback;
  `NoNewPrivs=1`, `Seccomp=2`, `unshare` refused.

## Decisions
- Write roots may not be, or contain, the home; and may not be, contain, or sit inside (files
  included) `~/.ssh`, `~/.gnupg`, `~/.goat2`, `~/.goat2-dev`, `~/.goat2-release` (lexical and
  canonical forms). The one exception is a folder strictly inside `<data folder>/worktrees/`, where
  GOAT-managed worktrees live. A home of `/` still protects `/.ssh`, `/.gnupg` and `/.goat2*`
  (review R1 P1 and P2, fixed with RED launcher and unit tests).
- Network and namespace tests prove the probe ran inside the sandbox and the kernel refused it, and
  count only namespaces the host allows unsandboxed (review R1 P2).
- The worktree exception applies to GOAT data folders only; a key store symlinked into a worktree
  stays protected (review R2 P1, RED unit test). On a host that refuses every unprivileged
  namespace by itself, the unshare check prints `NOT PROVED here` instead of failing (review R2 P2).
- An unusable memory setting is `Unavailable` (non-transient), with the reason; byte budgets below 64M
  are refused. Percentages are not floored (no RAM read at parse time).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p4-sandbox-linux-escape-cgroup` | P4-Sandbox-Linux | goat2-sandbox, goat2-engine-api | see PR (2026-12-10) |

## Verification Proofs
Observed on 0b2eae5462 and later tips of the branch, Linux:
- `cargo test --locked -p goat2-sandbox -p goat2-engine-api` -> all suites pass (sandbox lib 33, launcher
  12, linux_escape 5; engine-api lib 86, agent_memory_limit_linux 1).
- RED before the fix: `linux_escape::write_roots_that_are_or_contain_home_or_its_secret_stores_are_refused`
  (parent of home ran), `agent_memory_limit::tests::settings` and `imp::tests::falls_back_with_a_reason`.
- `cargo fmt --all --check`, `cargo clippy --locked -p goat2-sandbox -p goat2-engine-api --all-targets -- -D warnings`,
  `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass.
- `cargo test --locked -p goat2-host-projects sandbox` -> pass.

NOT RUN: macOS Seatbelt run of the stricter rule (shared code, compiled and unit-tested on Linux only);
a Linux machine with a working systemd user session (the "available" branches of the memory-limit
tests returned early here); Windows (unchanged code).

## Open Gaps
- P2: Linux `loopback_only` and allowlist network modes stay refused; they need a network namespace or
  an enforcing egress proxy.
- P3: Write roots in other secret folders (`~/.aws`, `~/.config/gh`, `GOAT2_DATA_DIR` outside home) are
  not protected by name; reads of secrets are governed only by `read_paths`.
