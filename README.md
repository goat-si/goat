<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/hero-dark.svg">
    <img alt="GOAT: your coding agents, on every machine you own, from any screen" src="./assets/readme/hero-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <a href="./docs/user/install.md">Install</a> ·
  <a href="https://github.com/goat-si/goat-releases/releases">Downloads</a> ·
  <a href="./docs/user">User guides</a> ·
  <a href="./structure/INDEX.md">How it is built</a>
</p>

<p align="center">
  <a href="https://github.com/goat-si/goat-releases/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/goat-si/goat-releases?include_prereleases&label=release&color=111111"></a>
  <a href="./LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-111111"></a>
  <img alt="macOS, Windows and Linux" src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-111111">
</p>

> [!IMPORTANT]
> **Active development has migrated to [GOAT 2 (`goat2` default branch)](https://github.com/goat-si/goat/tree/goat2).**
>
> - **GOAT 2** is now the default branch and ships Nightly builds at [trygoat.ai/goat2-download](https://trygoat.ai/goat2-download/).
> - **GOAT 1 (`dev` branch)** is in maintenance mode with **manual-triggered releases** until GOAT 2 stabilizes. Download the latest GOAT 1 Stable release (currently **`v0.1.20`**) from [goat-si/goat-releases](https://github.com/goat-si/goat-releases/releases).
> - Maintainers: see [GOAT 1 Maintenance & Manual Release Methodology](#goat-1-maintenance--manual-release-methodology) and the full runbook in [docs/internals/release-channels.md](./docs/internals/release-channels.md).

GOAT runs the coding agents you already use, such as Claude Code, Codex and Cursor, on the machines you own: your laptop, a desktop at home, an SSH server or a cloud machine. You steer all of them from one place, whether that is the desktop app, a browser or your phone. Agents can start work on another machine, follow it, and hear back when it finishes, and **Fleet** shows you what is running and what needs you.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/app-dark.png">
    <img alt="GOAT desktop and web app showing a synthetic Trailhead project: a sidebar of projects and threads, and a finished thread where an agent reports adding offline maps" src="./assets/readme/app-light.png" width="100%">
  </picture>
  <br>
  <sub>A synthetic demo project and conversation.</sub>
</p>

## Every machine is an environment

Each machine you work on runs a GOAT server. The server and the state it owns (projects, threads, provider sign-ins and memory) form an **environment**. Clients connect to as many environments as you like, and an environment can reach others: an SSH host gets its GOAT runtime on first use, a GOAT server you already run can be linked for agents with a pairing link, and on Windows a WSL distro runs its own environment.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/map-dark.svg">
    <img alt="Diagram: desktop, browser and phone clients connect to a GOAT environment on your machine. It holds projects, threads, providers, GOAT Bot and memory, and reaches SSH hosts, linked GOAT servers and WSL distros. Outside agents over MCP, and Slack or iMessage on a Mac, come in from below, and memory can be shared with other devices." src="./assets/readme/map-light.svg" width="100%">
  </picture>
</p>

## What GOAT adds

GOAT began as a fork of [T3 Code](https://github.com/pingdotgg/t3code) and keeps its fast, event-sourced core. On top of it, GOAT adds:

- **GOAT Bot.** Ask a question in the bot’s standing conversation, or give it work to delegate to a coding thread in the right project and environment. For delegated work, it tracks required results and shows the evidence in the task. The same bot answers in Slack, and over iMessage when the server runs on a Mac. See [GOAT Bot](./docs/user/goat-bot.md).
- **Agents that cross machines.** An agent can browse folders on an SSH host, start a thread or worktree there, move a thread over with its uncommitted changes, and wait for the result. Hosts download their own GOAT runtime, and [Boat](https://boat.dev) cloud machines work like any other SSH host.
- **Fleet.** One view of every connected machine and the agents working on it, with counts of threads that are running or waiting for you.
- **Memory.** GOAT can summarize finished conversations into memories for all projects, one project or one thread. You can pause conversation memory for an environment, or open **Turn memory** to see which memories reached a particular turn. The [memory guide](./docs/user/memory.md) covers importing and sharing memories.
- **Orchestration tools.** The GOAT MCP server gives agents `goat_*` tools to launch threads, watch them, get notified when they end, and report results to the thread that started them. Outside agents such as Claude Code, Codex and ChatGPT can connect to the same server.
- **Computer use.** Turn on computer use to let agents operate desktop apps and browser tabs. Desktop control uses Cua Driver on macOS, Windows and Linux. You can restrict which apps they use and enable **Strict input guards**. See [Computer use](./docs/user/computer-use.md) for setup and permissions.
- **Cloud agents.** Claude Cloud, Cursor Cloud and Devin Cloud appear as providers next to the local ones.
- **Its own desktop app.** The GOAT desktop app has its own app ID, data folder and update feed, so it installs beside the T3 Code app without sharing state. Its command line is `goat`.

## Quick start

1. **Set up a provider** on the machine that will do the work. Claude Code, Codex, Cursor, Grok Build, OpenCode, Antigravity, Pi, OmO, Muse Code, fx, ACP agents (including Oh My Pi) and the cloud providers are supported. The [provider table](./docs/user/install.md#providers) covers the command-line providers, [ACP providers](./docs/user/providers-acp.md) covers ACP agents, and cloud providers sign in from **Settings → Providers**.
2. **Install GOAT.** Download the desktop app for macOS, Windows or Linux from [goat-si/goat-releases](https://github.com/goat-si/goat-releases/releases), or install the `goat` command:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/goat-si/goat-releases/main/install.sh | sh
   ```

   On Windows, run `irm https://raw.githubusercontent.com/goat-si/goat-releases/main/install.ps1 | iex` in PowerShell. Intel Macs have the desktop app but no `goat` executable; see [Intel Macs](./docs/user/install.md#intel-macs).

3. **Start GOAT.** Open the desktop app, or run `goat` if you installed the command; it starts the server and opens the web app. On macOS and Linux, `goat service install` keeps the server running in the background. `goat --help` lists the rest.
4. **Add your other screens and machines.** Pair a phone or another browser with [remote access](./docs/user/remote-access.md), and add SSH hosts under **Settings → Connections**.

GOAT is published to the public [goat-si/goat-releases](https://github.com/goat-si/goat-releases) repository, which the install scripts, the desktop updater and `goat update` all read. It publishes stable releases, starting with v0.1.1, and Nightly builds. The install scripts follow the Nightly train unless you set `GOAT_CHANNEL=stable`.

## Hubs

<!-- Hub extension point: describe hub features here as they land on dev. Keep every claim to what dev ships. -->

Enable **Settings → Hub** on one environment to [run your fleet](./docs/user/hub.md). Pair your phone with that hub to reach its linked devices. To [share memories between devices](./docs/user/memory.md#share-between-devices), add the other device in the memory hub’s **Settings → Memory**.

## Documentation

| To                               | Read                                                                                                                                                                                                          |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Install, update and keep running | [Install](./docs/user/install.md) · [Updating](./docs/user/updating.md) · [Background service](./docs/user/background-service.md)                                                                             |
| Work in threads                  | [Threads and sidebar](./docs/user/thread-sidebar.md) · [Composer](./docs/user/composer.md) · [Permission modes](./docs/user/permission-modes.md) · [Keyboard shortcuts](./docs/user/keybindings.md)           |
| Work across machines             | [Remote access](./docs/user/remote-access.md) · [Move work to another machine](./docs/user/remote-access.md#let-an-agent-start-work-on-another-machine) · [Source control](./docs/user/source-control.md)     |
| Bring in agents and messages     | [Outside agents](./docs/user/outside-agents.md) · [Slack and iMessage](./docs/user/slack.md) · [Memory](./docs/user/memory.md)                                                                                |
| Set up providers                 | [Codex](./docs/user/providers-codex.md) · [Claude](./docs/user/providers-claude.md) · [OpenCode](./docs/user/providers-opencode.md) · [ACP](./docs/user/providers-acp.md) · [Pi](./docs/user/providers-pi.md) |
| Understand the code              | [Architecture overview](./docs/internals/overview.md) · [System map](./structure/INDEX.md) · [Contributing](./CONTRIBUTING.md)                                                                                |
| Release & maintain GOAT 1        | [Release channels & manual release runbook](./docs/internals/release-channels.md) · [Mac release runner](./docs/operations/goat-mac-release-runner.md)                                                        |

Every user guide lives in [docs/user](./docs/user).

## Development

### Install vp

GOAT builds with Vite+. Install the global `vp` command first:

```bash
# macOS / Linux
curl -fsSL https://vite.plus | bash
```

```powershell
# Windows
irm https://vite.plus/ps1 | iex
```

Then run `vp i` to install dependencies and `vp run dev` to start the server and web app. [Development](./docs/operations/development.md) covers dev state and sharing, and [CONTRIBUTING.md](./CONTRIBUTING.md) comes before your first PR.

## GOAT 1 Maintenance & Manual Release Methodology

Because `goat2` is now the repository's default branch, GOAT 1 (`dev`) operates in **manual-only release mode** until GOAT 2 stabilizes:

- **No scheduled releases:** Daily `schedule` triggers have been removed from [`.github/workflows/goat-nightly.yml`](./.github/workflows/goat-nightly.yml) on `dev`. Releases run only when dispatched manually against `--ref dev` (GitHub Actions keeps the workflow registered via a minimal `workflow_dispatch`-only stub on `goat2` that fails fast if dispatched on a non-`dev` ref).
- **One-command manual trigger:** Use [`scripts/release-goat1-manual.sh`](./scripts/release-goat1-manual.sh) to preflight `gh` auth, verify workflow registration and commit ancestry on `dev`, and dispatch:

  ```bash
  # Dry-run nightly from latest origin/dev HEAD (builds, signs, verifies; does not publish)
  bash scripts/release-goat1-manual.sh --channel nightly

  # Publish a Nightly release from latest origin/dev HEAD and watch the run
  bash scripts/release-goat1-manual.sh --channel nightly --publish --watch

  # Promote a published Nightly commit to Stable (bypasses GOAT_STABLE_HOLD=true and 24h soak)
  bash scripts/release-goat1-manual.sh --channel stable --sha <commit> --publish --watch
  ```

- **Hybrid build & publish path:** Signed and notarized macOS builds (`CLI darwin-arm64`, `Desktop macOS arm64/x64`) run on the self-hosted `goat-mac-studio` runner; Linux/Windows builds, assembly, and publishing run on GitHub-hosted runners (~40 minutes total for all 31 verified assets, `SHA256SUMS`, and updater manifests). Releases publish to [goat-si/goat-releases](https://github.com/goat-si/goat-releases/releases) and mirror to [goat-si/goat](https://github.com/goat-si/goat/releases).
- **Full runbook & pre-push caveat:** See [docs/internals/release-channels.md](./docs/internals/release-channels.md) for runner rationale, `GOAT_STABLE_HOLD=true` promotion rules, staging draft behavior on non-default `dev`, and validating/pushing `dev` commits with `.vite-hooks/goat-workflow-guard.mjs`.

## Lineage

GOAT began as a fork of [T3 Code](https://github.com/pingdotgg/t3code) by Ping, and its event-sourced core is still T3 Code's. On 2026-11-01 this repository's history was condensed into one starting commit, so it no longer shares T3 Code's git history; upstream changes are brought over by hand, and [devlog/_chase](./devlog/_chase/README.md) records how far GOAT has followed and where it deliberately differs. Thank you to the T3 Code team for the foundation.

## License

MIT. [LICENSE](./LICENSE) keeps the original T3 Code copyright notice. Icons: [Solar](https://www.figma.com/community/file/1166831539721848736) by 480 Design, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
