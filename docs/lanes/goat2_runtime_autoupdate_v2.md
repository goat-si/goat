# goat2_runtime_autoupdate_v2: runtime updates that take, and failures that say why (2026-12-05)

Owner report 2026-12-05 ~17:50 KST, Update dialog on Nightly 20261205.1: 16 machines / 28 updates; every cc VM showed
"Automatic update failed: Codex <0.167.2|0.172.0|0.173.0> → 0.174.0 failed 3 times; update it from the Update dialog";
three SSH-reached machines showed raw ssh errors. Lane thread on jun's MacBook Pro. Related lanes: goat2_updater_parity
(thr_18276a77, server/backoff policy), goat2_runtime_update_install_kinds (thr_3fb67c2a on cc-05, install kinds).

## Root causes (evidence: read-only GOAT tasks on cc-03, cc-08, cc-09, cc-10, 2026-12-05 ~08:50Z)

| Symptom | Cause | Fixed by |
|---|---|---|
| Codex "→ 0.174.0 failed 3 times" on every cc VM | The fleet runs Nightly 20261205.1 (source 3e6d0dcfa68), older than the install-kind fix. Its updater ran `npm install -g @openai/codex@latest` (the npm logs show it succeeding into `~/.nvm/versions/node/v26.12.1`, now 0.174.0) and then read the version from `~/.local/bin/codex`, which is the standalone installer's copy (`~/.codex/packages/standalone/current` → `releases/0.167.2-…`, first on the login PATH and on the probe's prepended PATH). Each round said "still on 0.167.2"; after 3 the target `local:codex@0.174.0` was held GaveUp in `~/.goat2/auto-update.json`. No `runtime-locations` record exists on these hosts yet. | Install kinds `4a9688229a` (on goat2): the standalone copy is updated with `codex update` under the `CODEX_HOME` that owns it. **But** the persisted give-up would keep the fixed build from trying 0.174.0 until Codex 0.175: slice A below. |
| "failed 3 times" without a reason | The give-up message kept no per-target reason. | Slice A: the message names the last failure. |
| `goat2-pen-desktop-win`, `goat2-pen-travel-mbp`: "Connection closed by UNKNOWN port 65535" | Both are bound Pen members that Pen reports `online: false` (`goat2-pen ls --json`). The updater dialed them anyway; ssh prints that line when its ProxyCommand (`goat2-pen pipe %n 22`) ends at once. | Slice B: members Pen sees offline are reported offline without ssh. |
| `goat2-pen-desktop-7ita50e`: "No ED25519 host key is known … Host key verification failed" | The Windows PC is online on Pen but publishes no SSH host key to Pen, so Pen's `~/.ssh/goat2-pen/known_hosts` has no line for it (Pen prints "no ssh host keys from …", pen/internal/cli/ls.go:65-71; on Windows the usual cause is no OpenSSH Server or Pen unable to read `%ProgramData%\ssh\ssh_host_*_key.pub`, pen/internal/daemon/hostkeys_windows.go). | Slice B: the sentence says so and points at `goat2-pen ls` on that machine. The machine updates its own GOAT 2 server (Task Scheduler) either way. |

What the 31a slices do for this: `goat2_runtime_update_ocx_pinned` and `goat2_runtime_update_shadowed_copies` make the
probe list every copy on the login PATH and update the copy that runs; with them a cc VM's Codex row is the
standalone install and its update is `codex update`. They do not reset the stored give-up (slice A) or touch
reachability messages (slice B).

## Slices

| Slice | Branch | Status |
|---|---|---|
| A: failures recorded by another GOAT 2 build start over (`recordedBy`); a given-up target names its last failure (`failureReasons`). goat2-fleet + service/auto_update.rs | `goat2_runtime_autoupdate_v2@5d53e2dd105`, stacked on goat2_updater_parity@b1fb2205947 | READY at Desk A; terra xhigh APPROVE; red/green on cc-14 |
| B: Pen-offline members are not dialed; ssh's own failures before a session become sentences with the fix. service/fleet_reach.rs, fleet_updater.rs, pen_links.rs device_online, core wiring | `goat2_runtime_autoupdate_v2_pen@03786928056`, stacked on shadowed_copies@4232f3b44da | READY at Desk A; R1 P1 fixed, R2 APPROVE; red/green on lidge |
| TS: a machine known only by its Pen alias is named by its Pen name in the dialog | squash `0c99300338a` | LANDED |

## Decisions (no owner decision needed; recorded here)

- **Give-ups are per build.** How a runtime is updated is part of the GOAT 2 build, so a new build gets its own 3 tries
  at a target an older build gave up on; a record without `recordedBy` (every record written before this slice)
  starts over. Cost: a target that keeps failing gets 3 more tries per Nightly, inside the existing backoff. GOAT 1
  never auto-updates provider CLIs (its provider updates are click-only; its server loop skips the last failed target,
  apps/server/src/cloud/autoUpdatePolicy.ts:30-45 @ 916b5ccc1b2), so there is no v1 rule to copy for CLIs.
- **No version pin for standalone Codex.** `codex update` has no version argument; the installer accepts
  `CODEX_RELEASE`, but an explicit pin removes Codex's own `auto-update-version` marker (Codex
  scripts/install/install.sh), changing how that install updates itself. GOAT runs the plain update and verifies the
  version afterwards.
- **Reachability comes from Pen first, ssh text second.** Pen's member list is the source for online/offline; ssh's
  diagnostic lines are matched whole (as GOAT 1 does, apps/server/src/hub/disposable/EnrollHost.ts:29-40) and only
  on ssh's own exit 255.

## How each tool updates itself (research 2026-12-05)

Sources: open-source code pinned in the research corpus (OpenAI Codex `065e18b04021`, Gemini CLI `15d646510d58`,
OpenCode `8cf8592b392f`, Orca `1ff2ea4ccf43`, T3 Code `efbd62a7a700`, GOAT 1 `916b5ccc1b2`) and the vendors'
public docs (URLs inline). "Verify" for every row: re-resolve the copy that runs (first on the login PATH, and the
provider's configured binary), run that exact path with `--version`, and name any other copy.

| Tool | Install kind (how to tell) | Update command (non-interactive) | Latest from | Notes, rollback |
|---|---|---|---|---|
| Codex | standalone: real path under `$CODEX_HOME/packages/standalone/releases` (codex-rs/install-context/src/lib.rs:291-325) | `codex update` with that `CODEX_HOME` = `curl -fsSL https://chatgpt.com/codex/install.sh` run with `CODEX_NON_INTERACTIVE=1` (codex-rs/tui/src/update_action.rs:46-60); needs curl; no prompt | releases.openai.com/codex/channels/latest, GitHub fallback | swaps `current`, keeps `selection-history`; rollback: installer with `CODEX_RELEASE=<v>` (clears auto-update marker); [docs](https://developers.openai.com/codex/developer-commands?surface=cli#cli-codex-update) |
| Codex | npm / bun / pnpm global (wrapper sets `CODEX_MANAGED_BY_*`, codex-cli/bin/codex.js:197-234) | the npm of the owning prefix: `npm install -g --prefix <p> @openai/codex@<v>`; `bun install -g`; `pnpm add -g` | npm registry | Codex's own `codex update` runs a bare `npm install -g`, which writes the *configured* prefix, not necessarily the running copy (the cc VM bug) |
| Codex | Homebrew cask (`/opt/homebrew`, `/usr/local` heuristic) | `brew upgrade --cask codex --no-ask` | Homebrew cask API | GOAT shows, does not run (managed elsewhere) |
| Codex | Windows standalone | `irm https://chatgpt.com/codex/install.ps1 \| iex` with `CODEX_NON_INTERACTIVE=1` | same channel | in-use `codex.exe` can fail the swap; [Windows deployment](https://developers.openai.com/codex/enterprise/windows-deployment) |
| Claude Code | native (`~/.local/share/claude/versions/`) | `claude update` | downloads.claude.ai channel | background auto-update by default (`DISABLE_AUTOUPDATER`); pin `claude install <v>`; [setup](https://code.claude.com/docs/en/setup) |
| Claude Code | npm / Homebrew / WinGet / apt-dnf-apk | npm: `npm install -g @anthropic-ai/claude-code@latest`; others by their manager | npm / cask / catalog | GOAT 1 treats WinGet and Chocolatey as manual (WinGet `claude update` can exit 0 without updating) |
| Cursor CLI | install script / Homebrew cask `cursor-cli` | `cursor-agent update` / `brew upgrade --cask cursor-cli` | downloads.cursor.com | no pin documented; [reference](https://cursor.com/docs/cli/reference/parameters.md) |
| Gemini CLI | npm, pnpm, yarn, bun, Volta, Homebrew, npx (packages/cli/src/utils/installationInfo.ts:36-214) | `npm install -g @google/gemini-cli@latest` (or that manager's) | npm dist-tags | Homebrew formula deprecated 2026-12-18; npx has nothing to update; [install](https://geminicli.com/docs/get-started/installation/) |
| OpenCode | curl (`~/.opencode/bin`), npm, pnpm, bun, brew, scoop, choco (packages/opencode/src/installation/index.ts:180-212) | `opencode upgrade --method <m>`; V2 is `@opencode/cli`, V1 `opencode-ai` (never cross) | GitHub / npm | GOAT 1 keeps the generations apart (provider-opencode driver.ts:115-145); [upgrade](https://opencode.ai/docs/cli/commands/#upgrade) |
| Antigravity `agy` | Google installer (`~/.local/bin/agy`) / cask | `agy update` | Google rollout | background updater (`AGY_CLI_DISABLE_AUTO_UPDATE`); [quickstart](https://antigravity.google/docs/getting-started?tab=cli) |
| T3 Code | desktop app, package managers, standalone `t3`, npx | `t3 update --yes` (`t3 update <v> --allow-downgrade` to pin/roll back); desktop: in-app Update | GitHub stable/nightly, npm `t3` | [updating](https://t3.codes/docs/updating) |
| Orca | desktop (DMG/EXE/AppImage/deb/rpm), tap cask, bundled CLI | in-app updater (Check / Install / Off); `brew upgrade --cask --greedy stablyai/orca/orca`; deb/rpm need the shown `sudo` command | GitHub releases feed per platform (src/main/updater/releases/updater-release-feed.ts) | CLI follows the app; [updates](https://orca.dev/docs/install#updates) |
| Aside | browser app; `aside` CLI (`~/.local/bin/aside` → `~/.aside/cli/Aside CLI.app`) | app: its own updater; CLI: `aside update --yes` | releases.aside.com | [CLI guide](https://docs.aside.com/help/developers.md) |
| GOAT 1 provider CLIs | maintenanceResolver.ts (npm prefix, Vite+, Bun, pnpm, Yarn, Volta, Homebrew; Nix/mise manual) | the owning manager with `--prefix` / `--allow-scripts` (maintenanceResolver.ts:447-551) | owning npm config registry (:715-763) | click-only; verifies by re-probing the provider instance (providerMaintenanceRunner.ts:348-395) |

## Fix forward (not in these slices)

- Apply/sync paths still show raw (redacted) ssh text when a machine drops between check and apply (review B, P2).
- Windows targets reached over SSH get a POSIX `sh` probe; detect Windows and say what to do there (GOAT 1 detects it,
  apps/server/src/device/SshDeviceHost.ts:137-174). The Windows machines update their own server already.
- A presence change does not re-probe a cached result; the person uses Check again (review B, P2).
- Test coverage for the build reset across a pending server confirmation and a persisted multi-target round trip
  (review A, P2).
- From the install-kinds lane: latest versions from the owning npm's registry, Vite+/Bun global channels, OpenCodex
  plan schema checks.

## Verification on the fleet

Pending: after Desk A lands slices A and B and a Nightly carries them (with 4a9688229a and 31a), check on each cc VM that
the automatic round updates the standalone Codex (`~/.local/bin/codex --version` = latest) and that
`auto-update.json` shows `recordedBy` = the new build and no `local:codex@…` failures. Table to follow.

