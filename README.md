# GOAT 2

**Bot-first, lightweight, multi-engine desktop and mobile Agent Development Environment (ADE).**

GOAT 2 puts bots in the foreground and folds worker threads beneath them, backed by a standalone Rust engine host (`goat2-host`), a zero-hub encrypted machine mesh (Pen 2), file-first thread logs and Markdown memory, and per-run **runtime stamps** recording the exact CLI version, model, machine, account, permissions, and workspace behind every run.

## Highlights

- **Electron desktop shell** — Thin Electron shell in [`apps/desktop`](apps/desktop) focused on windows and the in-app browser, decoupled from the engine process.
- **Standalone Rust engine host & CLI** — Independent `goat2-host` daemon and `goat2` CLI in [`crates/goat2-host`](crates/goat2-host), speaking WebSocket (`/ws`) and HTTP (`/health`, `/mcp`) without blocking the UI.
- **Multi-engine orchestration** — Drives official CLIs and agent protocols directly: Codex (`goat2-engine-codex`), Claude Code (`goat2-engine-claude`), ACP agents including Antigravity, Grok, fx, and registry agents (`goat2-engine-acp`), plus SDK and RPC engines (Cursor, OpenCode, Muse, Pi, OmO) through [`crates/goat2-engine-sdk`](crates/goat2-engine-sdk) and [`apps/engine-helper`](apps/engine-helper).
- **Computer Use** — Bounded QuickJS screen-cell runtime in [`crates/goat2-screen-cell`](crates/goat2-screen-cell) paired with the pinned `cua-driver` desktop automation helper.
- **File-first threads & synced memory** — Per-thread folder storage (`goat.jsonl` + `card.json`, no duplicate transcript database) in [`crates/goat2-thread-store`](crates/goat2-thread-store), paired with a Markdown + FTS5 memory layer and Pen 2 multi-device sync engine in [`crates/goat2-memory`](crates/goat2-memory).
- **Progressive MCP control plane** — Built-in `/mcp` endpoint exposing `goat_describe` and `goat_call` for discoverable, permission-checked thread, task, fleet, and computer-use control.
- **Pen 2 zero-hub machine mesh** — End-to-end encrypted Go mesh daemon (`goat2-pen`) in [`pen/`](pen/) with key-derived machine identities, relay ciphertext forwarding, and fleet coordination via [`crates/goat2-mesh`](crates/goat2-mesh) and [`crates/goat2-control`](crates/goat2-control).
- **Mobile companion** — Expo (iOS & Android) client in [`apps/mobile`](apps/mobile) for monitoring bots, answering approvals, and checking threads on the go.

## Architecture

```mermaid
flowchart LR
  subgraph Clients
    Desktop["Desktop (apps/desktop)"]
    Web["Web UI (apps/web)"]
    Mobile["Mobile (apps/mobile)"]
  end

  Host["goat2-host (Rust)"]

  subgraph Subsystems
    Engines["Engines (Codex · Claude · ACP · SDK)"]
    Store["Threads & Memory (goat.jsonl · Markdown + FTS5)"]
    CU["Computer Use (goat2-screen-cell · cua-driver)"]
    Mesh["Pen 2 Mesh (goat2-pen · goat2-mesh · goat2-control)"]
    MCP["MCP Control Plane (/mcp · goat_describe · goat_call)"]
  end

  Desktop --> Web
  Web -- "/ws" --> Host
  Mobile -- "/ws" --> Host
  Host --> Engines
  Host --> Store
  Host --> CU
  Host --> Mesh
  Host --> MCP
```

## Repository Layout

### Apps

| Path | Description |
|---|---|
| [`apps/desktop`](apps/desktop) | Electron desktop shell (windows, preload bridge, in-app browser) |
| [`apps/web`](apps/web) | React UI (`@goat2/web`): Bot Home (Roster, Chat, Overview) and Thread view |
| [`apps/mobile`](apps/mobile) | Expo mobile companion app (iOS & Android) |
| [`apps/engine-helper`](apps/engine-helper) | Node stdio JSONL helper for SDK-only engines (Cursor, OpenCode, Muse) |
| [`apps/forge-helper`](apps/forge-helper) | Machine-wide forge adapter over stdio JSONL (GitHub, GitLab, Forgejo, Bitbucket, Azure DevOps) |

### Rust Crates

| Crate | Description |
|---|---|
| [`crates/goat2-host`](crates/goat2-host) | Engine host daemon (`goat2-host`) and CLI (`goat2`) |
| [`crates/goat2-contracts`](crates/goat2-contracts) | Shared wire and disk contracts (`ts-rs`, JSON Schema) |
| [`crates/goat2-thread-store`](crates/goat2-thread-store) | Per-thread folder store (`goat.jsonl`, `card.json`, rebuildable card index) |
| [`crates/goat2-memory`](crates/goat2-memory) | Markdown + FTS5 memory layer and Pen 2 multi-device sync engine |
| [`crates/goat2-engine-api`](crates/goat2-engine-api) | Engine seam traits and types shared across drivers |
| [`crates/goat2-engine-codex`](crates/goat2-engine-codex) | Codex `app-server` JSON-RPC stdio driver |
| [`crates/goat2-engine-claude`](crates/goat2-engine-claude) | Claude Code `stream-json` stdio driver |
| [`crates/goat2-engine-acp`](crates/goat2-engine-acp) | ACP driver (Antigravity, Grok, fx, and ACP registry agents) |
| [`crates/goat2-acp-mcp-bridge`](crates/goat2-acp-mcp-bridge) | Stdio-to-HTTP MCP bridge for ACP agents without native HTTP MCP |
| [`crates/goat2-engine-sdk`](crates/goat2-engine-sdk) | SDK & JSONL RPC drivers (Cursor, OpenCode, Muse, Pi, OmO) |
| [`crates/goat2-screen-cell`](crates/goat2-screen-cell) | Bounded QuickJS evaluation core for Computer Use screen cells |
| [`crates/goat2-secret-redaction`](crates/goat2-secret-redaction) | Rust secret redaction engine backed by the shared ruleset |
| [`crates/goat2-mesh`](crates/goat2-mesh) | Host-side Pen 2 device mesh client and service stream |
| [`crates/goat2-fleet`](crates/goat2-fleet) | Local device measurement and fleet projection |
| [`crates/goat2-control`](crates/goat2-control) | OpenRaft control record for leases, placement, schedules, and inbox index |
| [`crates/goat2-parity`](crates/goat2-parity) | Behaviour specs and recorded-session verification harness |

### Packages, Mesh, Native & Tooling

| Path | Description |
|---|---|
| [`packages/contracts`](packages/contracts) | TypeScript Effect Schema contracts |
| [`packages/contracts-rs`](packages/contracts-rs) | Generated TypeScript bindings from `goat2-contracts` |
| [`packages/runtime-stamp`](packages/runtime-stamp) | `RuntimeStamp` schema capturing CLI, model, machine, and workspace provenance |
| [`packages/provider-icons`](packages/provider-icons) | Provider marks and `ProviderChip` components |
| [`packages/bot-face`](packages/bot-face) | Bot avatar faces and badge rendering |
| [`packages/agent-cursor`](packages/agent-cursor) | Agent cursor state and overlay primitives |
| [`packages/secret-redaction`](packages/secret-redaction) | Shared secret redaction ruleset (`rules.json`) |
| [`packages/usage-model`](packages/usage-model) | Token and cost usage models |
| [`packages/v1`](packages/v1) | Shared client runtime, provider adapters, Pen protocol, and source-control packages |
| [`pen`](pen) | Pen 2 zero-hub encrypted mesh daemon (`goat2-pen`, Go) |
| [`native`](native) | Native terminal VT integration (`libghostty-vt`) |
| [`scripts`](scripts) | Build, staging, preflight, ratchet, and verification scripts |
| [`docs`](docs) | Architecture structure, decisions, parity specs, and operational docs |

## Requirements

- **Node.js** `26.12.1` (see [`package.json`](package.json))
- **pnpm** `12.14.0`
- **Rust** `1.95` (edition 2024, see [`rust-toolchain.toml`](rust-toolchain.toml) and [`Cargo.toml`](Cargo.toml))
- **Go** `1.26.0` (only when building [`pen/`](pen/), see [`pen/go.mod`](pen/go.mod))

## Quick Start

Install workspace dependencies:

```sh
pnpm install
```

Run the web UI in prototype mode (`http://127.0.0.1:5733`):

```sh
pnpm dev:web
```

Run the Rust engine host (`goat2-host`, prints its ready line and serves `GET /health` and `/ws`):

```sh
cargo run -p goat2-host
```

Launch the Electron desktop shell:

```sh
pnpm dev:desktop
```

For Pen 2 multi-machine mesh installation and setup, see [`pen/README.md`](pen/README.md).

## Build & Test

```sh
pnpm typecheck                       # Typecheck all TypeScript workspace packages (pnpm -r typecheck)
pnpm check:ratchets                  # Enforce repository size and quality ratchets
pnpm --filter @goat2/web test        # Run web unit tests (Vitest)
cargo test --workspace --locked      # Run all Rust workspace tests
```

## Documentation

- [Code Structure & Boundaries](docs/structure/README.md) — Process topology, on-disk layout, wire protocol, and dependency rules ([`docs/structure/`](docs/structure/))
- [Architecture & Product Decisions](docs/DECISIONS.md) — Recorded engineering and product decisions
- [Behaviour Parity Specifications](docs/parity/README.md) — Written contracts for threads, queues, inbox, mesh, and tools ([`docs/parity/`](docs/parity/))

## License

MIT — see [LICENSE](LICENSE). Third-party notices: [NOTICE](NOTICE).
