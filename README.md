<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/hero-dark.svg">
    <img alt="GOAT 2: bot-first coding agents, on every machine you own, from any screen" src="./assets/readme/hero-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://trygoat.ai/goat2-download/">Download Nightly</a> ·
  <a href="https://github.com/goat-si/goat2-releases/releases">Releases</a> ·
  <a href="#quick-start-nightly">Install server</a> ·
  <a href="./pen/README.md">Pen 2 mesh</a> ·
  <a href="./docs/structure/README.md">How it is built</a> ·
  <a href="https://github.com/goat-si/goat/tree/dev">GOAT 1 (Stable)</a>
</p>

<p align="center">
  <a href="https://github.com/goat-si/goat2-releases/releases"><img alt="Latest GOAT 2 Nightly" src="https://img.shields.io/github/v/release/goat-si/goat2-releases?include_prereleases&label=nightly&color=111111"></a>
  <a href="#migration-status"><img alt="Migrating from GOAT 1 — Nightly only" src="https://img.shields.io/badge/status-migrating%20%7C%20nightly--only-111111"></a>
  <a href="./LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-111111"></a>
  <img alt="macOS, Windows and Linux" src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-111111">
</p>

<a id="migration-status"></a>

> [!IMPORTANT]
> **Migration from GOAT 1 (`dev`) is in progress — GOAT 2 currently ships Nightly builds only.**
>
> - Active development has moved to **`goat2`** (now the default branch), and GOAT 2 is actively migrating remaining workflows and acceptance coverage from GOAT 1.
> - Only **Nightly** builds are available right now ([trygoat.ai/goat2-download](https://trygoat.ai/goat2-download/) · [goat-si/goat2-releases](https://github.com/goat-si/goat2-releases/releases)). Stable releases will be promoted once the full acceptance suite passes.
> - Need a **Stable** release today? Use **GOAT 1** on the [`dev` branch](https://github.com/goat-si/goat/tree/dev) ([goat-si/goat-releases](https://github.com/goat-si/goat-releases/releases), currently `v0.1.20`), which continues receiving manual releases until GOAT 2 stabilizes.
> - **Side-by-side safe:** GOAT 2 Nightly uses its own app ID (`si.goat.goat2.nightly`), port (`3874`), and data directory (`~/.goat2`), completely isolated from GOAT 1 (`~/.goat/desktop` and `~/.goat/desktop-nightly`).

GOAT 2 is a bot-first, lightweight, multi-engine Agent Development Environment (ADE) that runs the coding agents you already use — Codex, Claude Code, ACP agents, Cursor, OpenCode, Muse, Pi, and OmO — on the machines you own. It puts bots in the foreground and folds worker threads beneath them, backed by a standalone Rust engine host (`goat2-host`), a zero-hub encrypted machine mesh (**Pen 2**), file-first thread logs and synced Markdown memory, and per-run **runtime stamps** recording the exact CLI version, model, machine, account, permissions, and workspace behind every run.

## Every machine in a zero-hub mesh

Each machine you work on runs a standalone Rust `goat2-host` daemon decoupled from the UI. Desktop, browser, and mobile clients talk to your local host over WebSocket (`/ws`), while **Pen 2** (`goat2-pen`) links your laptops, desktops, and headless servers into an end-to-end encrypted peer mesh with key-derived identities and relay ciphertext forwarding — no central hub required.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/map-dark.svg">
    <img alt="Diagram: desktop, browser and phone clients connect over WebSocket to goat2-host on your machine, which manages bots, file-first threads, multi-engine drivers, Markdown memory, Computer Use and progressive MCP, and links peer machines over the Pen 2 zero-hub encrypted mesh" src="./assets/readme/map-light.svg" width="100%">
  </picture>
</p>

## What GOAT 2 brings

- **Bot-first workspace & runtime stamps.** Keep long-lived bots in the foreground with delegated worker threads folded underneath, and inspect the exact `RuntimeStamp` (CLI version, model, machine, permissions, workspace) attached to every run.
- **Standalone Rust engine host & thin Electron shell.** `goat2-host` ([`crates/goat2-host`](./crates/goat2-host)) owns thread execution, storage, MCP, and fleet coordination independently of the thin Electron window shell ([`apps/desktop`](./apps/desktop)) and React UI ([`apps/web`](./apps/web)).
- **Multi-engine orchestration.** Drives official CLIs and protocols directly — Codex `app-server` ([`goat2-engine-codex`](./crates/goat2-engine-codex)), Claude Code `stream-json` ([`goat2-engine-claude`](./crates/goat2-engine-claude)), ACP agents including Antigravity, Grok, fx, and registry agents ([`goat2-engine-acp`](./crates/goat2-engine-acp)), plus native Cursor ([`goat2-engine-cursor`](./crates/goat2-engine-cursor)), OpenCode ([`goat2-engine-opencode`](./crates/goat2-engine-opencode)), Muse, Pi and OmO ([`goat2-engine-sdk`](./crates/goat2-engine-sdk)); Slack runs in [`goat2-host-channels`](./crates/goat2-host-channels).
- **Pen 2 zero-hub encrypted mesh & Fleet.** End-to-end encrypted Go mesh daemon (`goat2-pen` in [`pen/`](./pen)) paired with [`goat2-mesh`](./crates/goat2-mesh), [`goat2-fleet`](./crates/goat2-fleet), and OpenRaft coordination ([`goat2-control`](./crates/goat2-control)) for remote threads, files, terminals, Git panels, and placement across machines.
- **File-first threads & synced Markdown memory.** Per-thread folder storage (`goat.jsonl` + `card.json` with a rebuildable SQLite card index, no duplicate transcript database) in [`goat2-thread-store`](./crates/goat2-thread-store), paired with Markdown + FTS5 memory and multi-device Pen 2 sync in [`goat2-memory`](./crates/goat2-memory).
- **Progressive MCP control plane.** Built-in `/mcp` endpoint exposing `goat_describe` and `goat_call` for discoverable, permission-checked thread, task, fleet, and computer-use control, plus [`goat2-acp-mcp-bridge`](./crates/goat2-acp-mcp-bridge) for stdio-only agents.
- **Computer Use & isolated browser automation.** Bounded QuickJS screen-cell runtime ([`goat2-screen-cell`](./crates/goat2-screen-cell)) paired with the pinned `cua-driver` desktop automation helper and the sandboxed Rust DirectCDP headless browser ([`direct_cdp`](./crates/goat2-host-screen/src/direct_cdp/)) with capture-time secret redaction.
- **Mobile companion & channels.** Expo iOS and Android companion app ([`apps/mobile`](./apps/mobile)) for monitoring bots, answering approvals, and inspecting remote threads on the go, plus Slack and pluggable channel sidecars ([`goat2-host-channels`](./crates/goat2-host-channels)).

## Quick start (Nightly)

> **Reminder:** Only **Nightly** builds are published while migration from GOAT 1 is underway. Pass `--channel nightly` (or `-Channel nightly` on Windows) when running the headless installer.

1. **Set up a provider CLI** on the machine that will run your agents (for example Codex, Claude Code, Cursor, OpenCode, or an ACP agent).
2. **Install GOAT 2 (Nightly).**
   - **Desktop app:** Download the latest Nightly build for macOS (Apple Silicon, Developer ID signed & notarized), Linux (`x64` / `arm64`), or Windows (`x64` / `arm64`) from [trygoat.ai/goat2-download](https://trygoat.ai/goat2-download/) or [goat-si/goat2-releases](https://github.com/goat-si/goat2-releases/releases).
   - **Headless server & CLI (`goat2-host`, `goat2`):**

     ```bash
     # macOS (Apple Silicon) & Linux (x64, arm64)
     curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.sh | sh -s -- --channel nightly
     ```

     ```powershell
     # Windows (x64, arm64 — PowerShell)
     iwr -useb https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.ps1 -OutFile install-goat2-server.ps1
     powershell -NoProfile -ExecutionPolicy Bypass -File .\install-goat2-server.ps1 -Channel nightly
     ```

3. **Check your host and connect your machines.** Run `goat2-host status` (or open **GOAT 2 (Nightly)**) to verify the host is running, and follow [`pen/README.md`](./pen/README.md) to link additional machines into your Pen 2 mesh.

### Release channels & isolation

All GOAT 2 channels use separate bundle IDs, ports, and data directories so they run cleanly beside each other and beside GOAT 1 (`~/.goat/`):

| Channel | Status | Desktop App | Bundle ID | Data Directory | Host Port |
|---|---|---|---|---|---|
| **Nightly** | **Available now** | `GOAT 2 (Nightly)` | `si.goat.goat2.nightly` | `~/.goat2` | `3874` |
| **Stable** | Upcoming (post-acceptance) | `GOAT 2` | `si.goat.goat2` | `~/.goat2-release` | `3875` |
| **Dev** | Local source builds | `GOAT 2 (Dev)` | `si.goat.goat2.dev` | `~/.goat2-dev` | `3873` |

Releases, signed desktop/host update feeds (`feeds/nightly.json`, `feeds/host-nightly.json`), and `SHA256SUMS` + `SHA256SUMS.sig` live in [goat-si/goat2-releases](https://github.com/goat-si/goat2-releases), independent of GOAT 1's [goat-si/goat-releases](https://github.com/goat-si/goat-releases). See [`docs/RELEASE.md`](./docs/RELEASE.md) for the full release and verification contract.

## Documentation

| Topic | Read |
|---|---|
| Downloads, channels & verification | [Release guide](./docs/RELEASE.md) · [Nightly downloads](https://trygoat.ai/goat2-download/) · [goat2-releases](https://github.com/goat-si/goat2-releases/releases) |
| Pen 2 encrypted machine mesh | [Pen 2 guide](./pen/README.md) |
| Code structure, processes & wire protocol | [Structure index](./docs/structure/README.md) · [Repository map](./docs/structure/00_map.md) · [Processes](./docs/structure/10_processes.md) · [On-disk data](./docs/structure/20_data.md) · [Wire protocol](./docs/structure/30_wire.md) |
| Layered Rust host crates | [Host crate architecture](./docs/structure/41_host_crates.md) |
| Architecture & product decisions | [Decisions](./docs/DECISIONS.md) · [Design](./docs/DESIGN.md) |
| Behaviour parity & v1 provenance | [Parity specs](./docs/parity/README.md) · [Provenance](./docs/PROVENANCE.md) |
| GOAT 1 (Stable, maintenance mode) | [`dev` branch](https://github.com/goat-si/goat/tree/dev) · [GOAT 1 releases](https://github.com/goat-si/goat-releases/releases) |

## Repository layout

| Area | Path | Description |
|---|---|---|
| **Desktop shell** | [`apps/desktop`](./apps/desktop) | Electron desktop shell (windows, preload bridge, tray, in-app browser) |
| **Web UI** | [`apps/web`](./apps/web) | React UI (`@goat2/web`): Bot Home (Roster, Chat, Overview), Thread view, Pull Requests |
| **Mobile app** | [`apps/mobile`](./apps/mobile) | Expo mobile companion app (iOS & Android) |
| **Rust workspace** | [`crates/`](./crates) | `goat2-host` facade + layered `goat2-host-*` crates, engine drivers, thread store, Markdown memory, Computer Use, mesh, fleet, OpenRaft control, and parity harness |
| **Shared TS packages** | [`packages/`](./packages) | Effect Schema contracts, generated `ts-rs` bindings ([`contracts-rs`](./packages/contracts-rs)), `RuntimeStamp`, provider/bot UI primitives, secret redaction, and the lifted v1 client closure ([`contracts`](./packages/contracts), [`shared`](./packages/shared), [`client-runtime`](./packages/client-runtime), [`pen-protocol`](./packages/pen-protocol)) |
| **Pen 2 mesh** | [`pen/`](./pen) | Zero-hub E2E encrypted mesh daemon (`goat2-pen`, Go) and mobile gomobile bindings |
| **Native & tooling** | [`native/`](./native) · [`scripts/`](./scripts) · [`docs/`](./docs) | Native VT terminal integration (`libghostty-vt`), build/release/ratchet scripts, and architecture/parity docs |

<details>
<summary>Full Rust crate &amp; package breakdown</summary>

#### Core & engine crates

| Crate | Description |
|---|---|
| [`crates/goat2-host`](./crates/goat2-host) | Engine host daemon (`goat2-host`), CLI (`goat2`), and facade over layered [`goat2-host-*`](./docs/structure/41_host_crates.md) crates |
| [`crates/goat2-contracts`](./crates/goat2-contracts) | Shared wire and disk contracts (`ts-rs`, JSON Schema) |
| [`crates/goat2-thread-store`](./crates/goat2-thread-store) | Per-thread folder store (`goat.jsonl`, `card.json`, rebuildable SQLite card index) |
| [`crates/goat2-memory`](./crates/goat2-memory) | Markdown + FTS5 memory layer and Pen 2 multi-device sync engine |
| [`crates/goat2-engine-api`](./crates/goat2-engine-api) | Engine seam traits and types shared across drivers |
| [`crates/goat2-engine-codex`](./crates/goat2-engine-codex) | Codex `app-server` JSON-RPC stdio driver |
| [`crates/goat2-engine-claude`](./crates/goat2-engine-claude) | Claude Code `stream-json` stdio driver |
| [`crates/goat2-engine-acp`](./crates/goat2-engine-acp) | ACP driver (Antigravity, Grok, fx, and ACP registry agents) |
| [`crates/goat2-acp-mcp-bridge`](./crates/goat2-acp-mcp-bridge) | Stdio-to-HTTP MCP bridge for ACP agents without native HTTP MCP |
| [`crates/goat2-engine-sdk`](./crates/goat2-engine-sdk) | SDK & JSONL RPC drivers (Cursor, OpenCode, Muse, Pi, OmO) |
| [`crates/goat2-screen-cell`](./crates/goat2-screen-cell) | Bounded QuickJS evaluation core for Computer Use screen cells |
| [`crates/goat2-secret-redaction`](./crates/goat2-secret-redaction) | Rust secret redaction engine backed by the shared ruleset |
| [`crates/goat2-sandbox`](./crates/goat2-sandbox) | OS process sandboxing primitives |
| [`crates/goat2-mesh`](./crates/goat2-mesh) | Host-side Pen 2 device mesh client and service stream |
| [`crates/goat2-fleet`](./crates/goat2-fleet) | Local device measurement, admission, and fleet projection |
| [`crates/goat2-control`](./crates/goat2-control) | OpenRaft control record for leases, placement, schedules, and inbox index |
| [`crates/goat2-parity`](./crates/goat2-parity) | Behaviour specs and recorded-session verification harness |

#### TypeScript packages

| Package | Description |
|---|---|
| [`packages/contracts`](./packages/contracts) | TypeScript Effect Schema contracts |
| [`packages/contracts-rs`](./packages/contracts-rs) | Generated TypeScript bindings from `goat2-contracts` |
| [`packages/runtime-stamp`](./packages/runtime-stamp) | `RuntimeStamp` schema capturing CLI, model, machine, and workspace provenance |
| [`packages/provider-icons`](./packages/provider-icons) | Provider marks and `ProviderChip` components |
| [`packages/bot-face`](./packages/bot-face) | Bot avatar faces and badge rendering |
| [`packages/agent-cursor`](./packages/agent-cursor) | Agent cursor state and overlay primitives |
| [`packages/secret-redaction`](./packages/secret-redaction) | Shared secret redaction ruleset (`rules.json`) |
| [`packages/usage-model`](./packages/usage-model) | Token and cost usage models |
| [`packages/contracts`](./packages/contracts) | `@goat2/contracts`: lifted v1 Effect Schema contracts |
| [`packages/shared`](./packages/shared) | `@goat2/shared`: lifted v1 shared helpers (Markdown pipeline, themes, relay auth, usage) |
| [`packages/client-runtime`](./packages/client-runtime) | `@goat2/client-runtime`: lifted v1 client runtime the mobile app runs (connections, state, GOAT 2 session) |
| [`packages/pen-protocol`](./packages/pen-protocol) | `@goat2/pen-protocol`: Pen wire and client (Noise, relay, tunnel) |

</details>

## Development

### Requirements

- **Node.js** `26.12.1` (see [`package.json`](./package.json))
- **pnpm** `12.14.0`
- **Rust** `1.95` (edition 2024, see [`rust-toolchain.toml`](./rust-toolchain.toml) and [`Cargo.toml`](./Cargo.toml))
- **Go** `1.26.0` (only when building [`pen/`](./pen), see [`pen/go.mod`](./pen/go.mod))

### Run locally

```sh
pnpm install                  # Install TypeScript workspace dependencies
pnpm dev:web                  # Start the React web UI (http://127.0.0.1:5733)
cargo run -p goat2-host       # Start the standalone Rust engine host (/health, /ws, /mcp)
pnpm dev:desktop              # Launch the Electron desktop shell
```

### Build & test

```sh
pnpm typecheck                       # Typecheck all TypeScript workspace packages
pnpm check:ratchets                  # Enforce repository size, layer, and quality ratchets
pnpm --filter @goat2/web test        # Run web unit tests (Vitest)
cargo test --workspace --locked      # Run all Rust workspace tests
```

On Linux with glibc older than 2.38 (Ubuntu 22.04, Debian 12), goat2-host's default `semantic-onnx` feature cannot link
the prebuilt static ONNX Runtime, and the build stops early with a message saying so. Pass the feature the Linux release
builds with to every cargo command that builds goat2-host, `check`, `clippy` and `--workspace` runs included:

```sh
cargo run -p goat2-host --features goat2-host/semantic-onnx-dynamic
cargo test --locked -p goat2-host --features goat2-host/semantic-onnx-dynamic
```

Packages that turn on goat2-memory's `semantic-onnx` some other way add `goat2-memory/semantic-onnx-dynamic` to the features
they already pass, for example `cargo run -p goat2-host-memory --example bekko_rss --features
semantic-onnx,goat2-memory/semantic-onnx-dynamic`. Such a build loads ONNX Runtime when it runs,
so semantic search and the tests that run ONNX inference need the pinned 1.31.1 `libonnxruntime.so`: set `ORT_DYLIB_PATH`
to its absolute path, put it beside the executable, or install it on the system library path.
`node scripts/release/fetch-server-runtime.ts --platform linux --arch x64 --out <dir> --cache-dir <dir>` (`--arch arm64`
on ARM) downloads it from Microsoft's NuGet package, with the server's Node and herdr-core, and checks its SHA-256.

## Code signing policy

Windows release files are moving to Authenticode signing. Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- Committers and reviewers: [lidge-jun](https://github.com/lidge-jun)
- Approvers: [lidge-jun](https://github.com/lidge-jun)
- Only files built by this repository's GitHub Actions release workflow are signed: GOAT 2's own executables and the installer, plus the desktop app exe (Electron's launcher with GOAT 2's app written in) if SignPath Foundation allows it. Each release signing request needs the manual approval of an approver; third-party files keep their upstream form.
- Privacy: [https://trygoat.ai/privacy-policy/](https://trygoat.ai/privacy-policy/)
- Verify a download in PowerShell with `Get-AuthenticodeSignature <file>` (a signed file reports `Valid`, signed by `CN=SignPath Foundation`).

The full policy is in [docs/security/code-signing.md](docs/security/code-signing.md).

## Lineage & License

GOAT 2 is the ground-up Rust-hosted successor to **GOAT 1** ([`dev` branch](https://github.com/goat-si/goat/tree/dev)), which began as a fork of [T3 Code](https://github.com/pingdotgg/t3code) by Ping. Selected UI and shared runtime modules lifted from GOAT 1 / T3 Code are tracked in [`docs/PROVENANCE.md`](./docs/PROVENANCE.md).

Shoutout to **Woonggi Min** ([@minpeter](https://github.com/minpeter)) for pioneering no-root physical iPhone control over CoreDevice userspace RSD and agent-ready phone-use ergonomics (`agent-iphone`), which inspired GOAT 2's physical iOS/iPadOS bridge and phone-use workflows.

MIT — see [`LICENSE`](./LICENSE). Third-party notices and attributions: [`NOTICE`](./NOTICE) and [`LICENSES/`](./LICENSES).
