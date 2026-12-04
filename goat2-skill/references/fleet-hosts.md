# Fleet hosts

Roles come from AGENTS.md and docs/lanes/PART1.md. OS, RAM and disk were read with GOAT `host.status` on
2026-12-04 16:22 UTC (RAM in GiB, disk in decimal GB; "free" changes hourly). "Not checked" means nobody has recorded
that value yet: run the commands at the bottom on that host and update this table. Before launching a heavy lane,
check the host's load and free disk with `host.status`; a host under 40 GB free refuses builds, so build on another
host instead of cleaning someone else's.

| Host | Role | OS / arch, RAM | Disk total / free | Go | kache | Known gaps |
|---|---|---|---|---|---|---|
| juns-macbook-pro (ssh `juns-macbook-pro-origin`) | owner's daily Mac: coordinator threads only; release tags are pushed from here | macOS | not checked | not checked | not checked | no heavy builds, load proofs or flake proofs here (AGENTS.md) |
| mac-studio | **Desk A**; lane G's Dev app build | macOS arm64, 64 GiB | 995 / 278 GB | not checked | required (AGENTS.md section 7); not checked | reserved for Desk A and the Dev build; Mac gates wait while load > cores |
| macmini | **Desk B**; macOS post-merge runs; token-free (git relay on lidge) | macOS arm64, 32 GiB | internal 245 / 73 GB; GOAT 2 data, worktrees, `target/` and kache store on the T7 at `/Volumes/GOAT2` | go1.26.0 at `/usr/local/go` (installed 2026-12-05; `/usr/local/bin/go` symlink for launchd) | store on the T7 (symlink) | `goat2-host`, `sshd-keygen-wrapper`, `kache-engine` need Full Disk Access or Removable Volumes, else `Interrupted system call`; tests must canonicalize paths (symlinked home/data dirs resolve onto /Volumes/GOAT2) |
| macbookpro2 | lanes; second macOS runner for post-merge `goat2-host*` checks | macOS arm64, 48 GiB | 995 / 334 GB | not checked | required; not checked | none recorded |
| macbookair | TS-only lanes; token-free | macOS arm64, 16 GiB | 245 / 137 GB | not checked | not needed | cannot link Rust (Command Line Tools older than its SDK) |
| lidge | Linux gates, independent reviews, load and flake loops, Android, release `--check-only` gates, Linux release builds (zigbuild at the glibc floor); hosts the `goat2-relay` git relay | Linux x86_64, 30 GiB | 1,967 / 950 GB | not checked | **not installed** (2026-12-05 release run: dev-machine-check fails on it; install is the owner's call) | gh 2.45 lacks `--slurp` (goat2-release.ts fallback pending); no arm64 Rust target |
| pen-linux | CI only (lidge-ci self-hosted runners) | Linux, 32 cores | not checked | not checked | not checked | no lanes, gates or load loops |
| cc-01 .. cc-05 (pen-cc VMs) | lanes, reviews, TS/web/desktop unit tests, typecheck, single-crate checks; token-free | Linux x86_64 VMs, 4 cores, 15.6 GiB | 272 GB each; free: cc-01 60, cc-02 88, cc-03 128, cc-04 242, cc-05 232 | cc-05: go1.22.2, older than `pen/go.mod`'s 1.26.0 (needs Go's toolchain download); others not checked | `rustc-wrapper = "kache"`, kache 2.4.0 on cc-05; no systemd user session | see "kache on the cloud VMs"; 2026-12-05: wrapper on cc-01..cc-10 (owner OK); `auto_recover_min_free_bytes = "40GiB"` set on cc-01/02/04/06/08/09, cc-03/05/07/10 still "120GiB" (owner to set); one VM's `~/Developer/goat2` was 1,592 commits behind |
| cc-06 .. cc-10 | lanes; some shared with the bot redesign lanes | Linux VMs | not checked | not checked | as cc-01..05 | fleet tasks there (kache rollout, cleanup) wait until the bot coordinator says the host has no cargo run |
| desktop-c795oh4 | Windows builds and tests | Windows | not checked | not checked | not checked | none recorded |

## kache on the cloud VMs

- `~/.cargo/config.toml` has `[build]` `rustc-wrapper = "kache"` and nothing else from us (no `CARGO_TARGET_DIR`, no
  incremental). Back up an existing file before adding the line.
- `kache config list`: the AGENTS.md section 7 keys, with `cache.auto_recover_min_free_bytes = "40GiB"`.
- Changing kache settings or the wrapper line is the owner's call. A lane reports what is missing and changes the
  config only when its brief carries the owner's OK.
- No systemd user session: `kache daemon install` fails ("no systemd user session is available"), nothing restarts the
  daemon after a reboot, and the daemon exits on its own to reload after any config edit. After every config edit and
  every VM restart:
  ```sh
  kache daemon status --json   # daemon_running must be true
  kache daemon start           # if it is not; waits until ready
  ```
  `scripts/dev-machine-check.sh` still suggests `kache daemon install` there; use `kache daemon start`. Do not work
  around the missing service with cron or shell profiles unless the owner asks.

## Refresh a row

From any GOAT thread: `host.status {host: "<name>"}` gives OS, RAM and disk. On the host itself, from a GOAT
worktree made from `origin/goat2`:

```sh
go version
kache --version
kache daemon status
kache config list
scripts/dev-machine-check.sh
```

None of these print command lines or environments. Never run `git remote -v` to identify a host's origin.
