---
name: goat2-fleet
description: "Operating rules for the GOAT 2 build fleet: which machine and which landing desk takes a branch, how to refresh a long-lived checkout before running ops scripts, kache on the cloud VMs (wrapper, recovery floor, restarting a daemon that has no login service), freeing disk safely, Go for the Pen gates, and the Nightly/TestFlight release gates (glibc 2.28 floor, v1-lift, pen2 in every bundle). Use when dispatching or running a goat2 lane on another machine, sending READY to a desk, running scripts/dev-machine-check.sh, disk-preflight.sh or sweep-lane.sh on a fleet host, fixing a kache or disk problem on a lane machine, or cutting a Nightly or TestFlight build."
---

# GOAT 2 fleet operations

Owner rules collected on 2026-12-05. `AGENTS.md` (disk, caches, review, secrets) and
`docs/operations/landing-speed.md` (READY format, trains) still apply; this skill adds what the fleet learned running
15+ lanes in parallel across many machines. Where it disagrees with an older lane brief, this file wins.

## 1. Machines and what they are for

| Host | OS | Role |
|---|---|---|
| `mac-studio` | macOS | **Desk A** (landing desk for protected paths, section 2); Dev app build host |
| `macmini` | macOS | **Desk B** (landing desk for everything else in Rust); macOS post-merge runs. Its GOAT 2 data, worktrees, `target/` folders and kache store live on the external SSD `/Volumes/GOAT2` |
| `lidge` | Linux | Linux gates, independent reviews, release `--check-only` gates, Linux release builds (zigbuild at the glibc floor) |
| `macbookpro2` | macOS | lanes, second macOS runner |
| `cc-01` ... `cc-10` | Linux (cloud VMs) | lanes. No systemd user session (section 4). Some are shared with the bot redesign lanes (section 7) |
| `juns-macbook-pro` | macOS | the owner's daily machine: coordinator threads only. **No heavy builds, load proofs or flake proofs here** |

Before launching a heavy lane, check the host's load and free disk (`host.status`); a host under 40 GB free refuses
builds (`scripts/disk-preflight.sh`), so run that lane's builds on another host instead of cleaning someone else's.

## 2. Which desk lands a branch

| Change | Lands it |
|---|---|
| docs / TypeScript only | the lane itself (`scripts/lane-merge.sh`) after its light check |
| touches `crates/goat2-host/`, `crates/goat2-contracts/` (or regenerated `packages/contracts-rs`), root `Cargo.toml`, a new external dependency in `Cargo.lock`, `.github/workflows/`, `scripts/lane-merge.sh`, `rust-toolchain.toml`, or `crates/goat2-host-core/src/core/{actor,commands,mcp_ops}.rs` | **Desk A** (mac-studio). Workflows and `lane-merge.sh` go as a train of one |
| any other Rust (one or more `goat2-host-*` or other crates), Pen-only (`pen/`) branches | **Desk B** (macmini) |

- Adding an in-workspace path dependency (for example `goat2-engine-api`) to one crate's `Cargo.toml`, and the one
  matching `Cargo.lock` line, stays Desk B work. A new external crate or version change goes to Desk A.
- A branch stacked on a parent goes to the desk that takes the parent, in the same or a later train.
- Both desks push `goat2` with a plain `git push` (the push is the lock); a rejected push means re-squash and
  re-gate. Never force-push. When one desk takes a branch from the other's queue, it tells the other desk first.
- Ordering that matters: a slice that makes a check **stricter** (for example `dev-machine-check.sh` refusing a
  missing kache wrapper) lands only after the slice that makes the fleet pass it (for example the kache daemon
  auto-restart). Otherwise every preflight on the fleet starts failing.

## 3. Refresh a long-lived checkout before running ops scripts

A machine's `~/Developer/goat2` can be far behind: on 2026-12-05 one VM's checkout was 1,592 commits old and its
`dev-machine-check.sh` enforced a kache rule the owner had changed days before. Lane worktrees are fine (GOAT creates
them from fresh `origin/goat2`); a long-lived checkout is not. Before running `dev-machine-check.sh`,
`disk-preflight.sh`, `sweep-lane.sh` or any other ops script from it:

```sh
cd ~/Developer/goat2
git status --porcelain | grep -q . && { echo "checkout dirty: report, do not run"; exit 1; }
[ "$(git rev-parse --abbrev-ref HEAD)" = goat2 ] || { echo "not on goat2: report, do not run"; exit 1; }
git fetch -q origin goat2 && git merge -q --ff-only origin/goat2
```

Never refresh `~/Developer/goat2` on a desk host while that desk is gating or merging there. The merge checkout
fetches only `goat2`, so `git rev-list --not --remotes` overstates unpushed commits; to ask whether a branch is
pushed, use `git ls-remote origin refs/heads/<branch>` and compare SHAs.

## 4. kache on the lane machines

Every lane machine uses kache 2.4.0+ as its rustc wrapper (owner approved for the cloud VMs on 2026-12-05):

- `~/.cargo/config.toml` has `[build]` `rustc-wrapper = "kache"` and nothing else from us (no
  `CARGO_TARGET_DIR`, no incremental). Back up an existing file before adding the line.
- `kache config list`: the AGENTS.md section 7 keys; `cache.auto_recover_min_free_bytes` is `"40GiB"` on the cloud
  VMs, since their disks are smaller than the 120 GiB some defaults assumed.
- **Changing kache settings, or the wrapper line, is the owner's call.** A lane reports what is missing; it changes
  the config only when its brief carries the owner's OK.
- **The cloud VMs have no systemd user session**, so `kache daemon install` fails there ("no systemd user session is
  available"). Without a login service, nothing restarts the daemon after a reboot, and the daemon exits on its own
  to reload after any config edit. Check and start it:

  ```sh
  kache daemon status --json   # daemon_running must be true
  kache daemon start           # if it is not; waits until ready
  ```

  Do this after every kache config edit and after a VM restart. Do not work around the missing service with cron or
  shell profiles unless the owner asks.

## 5. Freeing disk on a lane machine

Only build output may go, and only when it belongs to no live work. Never delete source, `.git`, `node_modules`,
the kache store or the pnpm store, and never `cargo clean` another lane's worktree. A `target/` qualifies when its
worktree is clean, its HEAD is on an origin branch (`git ls-remote`, section 3), no process has its working directory
or an open file inside, and nothing in it changed in the last 2 hours. Remove it through kache, preview first:

```sh
kache clean --dry-run <worktree folder>   # takes the PARENT folder and finds target/ inside it
kache clean --yes <worktree folder>
```

`pnpm store prune` is also safe. Anything that does not qualify (unpushed HEAD, the review worktree's `target/`
over budget, the merge checkout) is listed for the owner, never removed.

## 6. Go for the Pen gates

`pen/go.mod` pins the Go version (1.26.0 today). Any desk or lane that gates `goat2-host` needs Go, because
`crates/goat2-host/tests/seam_contracts.rs` runs `go test ./pen/internal/cli`, and `lane-merge.sh` runs the Pen gate
when `pen/` changes. Installing Go is the owner's job (AGENTS.md section 9). macmini has Go at `/usr/local/go`; if a
gate shell does not find `go`, prefix that one command with `PATH=/usr/local/go/bin:$PATH` instead of editing
profiles. Do not skip `seam_contracts` on a machine that has Go.

## 7. The bot redesign lanes

Bot work (`apps/web/src/bot-home/`, `apps/web/src/settings/bot/`, `apps/mobile/src/features/goat-bot/`,
`crates/goat2-control/`, `crates/goat2-host-core/src/bot/`, `crates/goat2-host-channels/`,
`crates/goat2-host-core/src/scheduled_tasks/`) is run by a separate bot coordinator with its own hosts. A lane that
needs to change one of those files sends the bot coordinator the file list and the hunk first, and rebases on its
landings. Fleet tasks on hosts the bot lanes use (kache rollout, cleanup) wait until the bot coordinator says that
host has no cargo run.

## 8. Releases (Nightly, TestFlight)

- A Nightly is cut from **one fixed SHA**. Other lanes keep landing while it is cut; nothing waits for the release.
- Gates, in order: full CI (`ci.yml` lane=full) green on that exact SHA (a known flake may be rerun once with
  `gh run rerun --failed`; any other red stops the release), then `node scripts/goat2-release.ts --sha <sha>
  --channel nightly --check-only` on lidge (parity, typecheck, ratchets, `python3 scripts/v1-lift.py --check`),
  then the tag push and the release workflow, then the published release, both update feeds and the Linux ABI
  verifier checked.
- **Linux glibc floor is 2.28.** Never call a glibc symbol newer than that directly from Rust: for example
  `libc::gettid()` (glibc 2.30) breaks the zigbuild link; use `libc::syscall(libc::SYS_gettid)`. std's own weak
  references are fine. `nm` shows a strong `U` reference as the problem.
- **pen2 ships in every installed bundle** (desktop app on each OS, the server archive and installers). The host finds
  the bundled `goat2-pen` next to its own binary before it looks on PATH. A release without pen2 is not published.
- An edit to a lifted GOAT 1 file must update its hash in `scripts/v1-lift.d/*.txt` and its `docs/PROVENANCE.md`
  row in the same branch; Repo Hygiene in CI runs `v1-lift.py --check`.
- TestFlight builds come from the released SHA; follow `docs/operations/mobile-testflight-goat2.md`.

## 9. Secrets in tool output

Besides AGENTS.md's rule on process command lines and environments: never print git remote URLs (`git remote -v`,
`git config --get remote.<name>.url`), since a remote URL can carry a credential. If one is printed, say where in the
report (never the value) so the owner can rotate it.

## 10. Reports

Lanes report only READY (format in `docs/operations/landing-speed.md` section 3), LANDED (with the squash SHA),
BLOCKED (with the one decision or fact needed), or done (per-row verdict table). No progress or waiting messages,
and no repeated READYs for an unchanged head. Every lane brief carries this skill's path
(`.agents/skills/goat2-fleet/SKILL.md`) and AGENTS.md.
