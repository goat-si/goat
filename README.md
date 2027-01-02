<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/hero-dark.svg">
    <img src="./assets/readme/hero-light.svg" width="100%" alt="GOAT 2. Bot-first coding agents, on every machine you own.">
  </picture>
</p>

<p align="center">
  <strong><a href="https://trygoat.ai/download/">Download</a></strong> ·
  <a href="https://trygoat.ai/how-it-works/">How it works</a> ·
  <a href="https://trygoat.ai/download/#waitlist">Get 1.0 news</a> ·
  <a href="#headless-server">Install a server</a> ·
  <a href="https://nightly.app.trygoat.ai">Web Nightly (restricted)</a> ·
  <a href="#architecture">Architecture</a>
</p>

**You sleep, GOAT works.** Claude Code, Codex and your other agents work on your own computers through the night and notify you when they need an answer or finish.

**GOAT 2** is a free, open-source, bot-first Agentic Development Environment (ADE). A standalone Rust host runs your coding agents on the machine you choose. You can start a task on your laptop, send the tests to a Linux server, and review the result from your phone.

Stay in one conversation while your bot delegates work. Child threads fold under the parent and report back when they finish. Each thread's log keeps its model and permission settings, and every later change to them, on the machine that runs the thread.

## Get started

Stable builds are available for macOS (Apple Silicon), Windows, and Linux. The iPhone and iPad app is on the [App Store](https://apps.apple.com/app/id6841968709), and the Android app is available as a Google Play test or an APK. The [download page](https://trygoat.ai/download/) picks the file for your device and lists every other one, Nightly included. Desktop, server and Android files are also on [GitHub](https://github.com/goat-si/goat2-releases/releases). [Sign up for 1.0 news](https://trygoat.ai/download/#waitlist) if you would rather wait.

1. **Sign in to your agent.** Install a supported CLI such as Codex or Claude Code and sign in on the machine where you want it to work.
2. **Open GOAT 2.** Give the [main bot](./docs/user-guides/bots-and-threads.md) a task in your project. Try “Find where we decide which requests to retry. Show me the tests before changing anything.”
3. **Add another machine when you need one.** Open **Settings → Machines → Add a machine** and follow the [pairing guide](./docs/user-guides/connecting-computers.md). The remote machine uses its own provider login.

### Headless server

Install the Rust host (`goat2-host`) and CLI (`goat2`) on a machine without a desktop. The installer takes the Stable channel unless you name another.

**macOS (Apple Silicon) and Linux (x64, arm64)**

```sh
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.sh | sh
```

**Windows (x64, arm64) in PowerShell**

```powershell
iwr -useb https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.ps1 -OutFile install-goat2-server.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\install-goat2-server.ps1
```

For Nightly, end the first command with `sh -s -- --channel nightly`, or add `-Channel nightly` in PowerShell. Both channels keep server data in `~/.goat2` unless you choose another folder.

Run `goat2-host status` to check the service. The [Pen 2 guide](./pen/README.md) covers joining a mesh by invite.

## Bring your own agents

GOAT talks directly to the official CLIs and SDKs on the execution machine. You keep your provider accounts and logins. Model requests don’t go through a GOAT proxy.

| Agent | How GOAT connects | Rust driver |
|---|---|---|
| Codex | `codex app-server` over JSON-RPC | [`goat2-engine-codex`](./crates/goat2-engine-codex) |
| Claude Code | `claude` with `stream-json` | [`goat2-engine-claude`](./crates/goat2-engine-claude) |
| OpenCode | 1.x and 2.x over HTTP and server-sent events (SSE) | [`goat2-engine-opencode`](./crates/goat2-engine-opencode) |
| Antigravity, Grok, fx and registry agents | Agent Client Protocol (ACP) | [`goat2-engine-acp`](./crates/goat2-engine-acp) |
| Muse, Pi, OmO and mhc | SDK drivers | [`goat2-engine-sdk`](./crates/goat2-engine-sdk) |

## Architecture

Each machine runs [`goat2-host`](./crates/goat2-host) independently of the window you use to reach it. Close the laptop you used to start a job on a server and the server keeps working.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/map-dark.svg">
    <img src="./assets/readme/map-light.svg" width="100%" alt="Desktop, web, mobile and Chrome clients reach the Rust host. It manages agents, threads, memory and tools, and connects to peer hosts over Pen 2.">
  </picture>
</p>

The Rust crates in [`crates/`](./crates) form a directed acyclic graph across layers 0 through 9. The [layer checker](./scripts/check-layers.py) enforces dependency direction and explicit same-layer exceptions.

| Client | What runs there |
|---|---|
| [Desktop](./apps/desktop) | A thin Electron shell provides windows, the tray and native integration for the [React UI](./apps/web). |
| [Web](./apps/web) | The browser connects to the host over [WebSocket](./docs/structure/30_wire.md) for live threads and controls. |
| [iOS](./apps/mobile-ios) and [Android](./apps/mobile-android) | The native SwiftUI and Jetpack Compose apps call the Rust client core through UniFFI ([`goat2-client-ffi`](./crates/goat2-client-ffi)) and connect over Pen 2. |
| [Chrome](./apps/chrome-extension) | The Manifest V3 extension connects selected tabs through Native Messaging. The bridge opens no TCP port. |

The earlier React Native app (`apps/mobile`) was retired on 2026-12-23. Its source stays on branch [`archive/rn-mobile-legacy`](https://github.com/goat-si/goat/tree/archive/rn-mobile-legacy), tag `archive-rn-mobile-legacy-20261223`.

### Connect machines with Pen 2

[Pen 2](./pen) is a zero-hub, end-to-end encrypted mesh written in Rust. Each machine derives its `nodeId` from its Ed25519 public key. Peers can connect directly or use a self-hosted relay that forwards only encrypted session traffic.

The [Pen 2 protocol](./pen/protocol/CONTRACT.md) uses Noise IK with X25519. When peers negotiate hybrid post-quantum key exchange, they combine **X25519 + ML-KEM-768**. Release signatures follow a [separate policy](#release-channels--isolation).

Open a remote thread, terminal, file or Git panel through [`goat2-mesh`](./crates/goat2-mesh). [`goat2-fleet`](./crates/goat2-fleet) tracks machine capacity. [`goat2-control`](./crates/goat2-control) uses OpenRaft to coordinate which machine holds a bot’s lease and where work runs.

### Threads, memory and code search

- **Threads.** [`goat2-thread-store`](./crates/goat2-thread-store) writes each thread to an append-only `goat.jsonl`. Its `card.json` and SQLite card index are rebuildable. [Full-text search](./crates/goat2-host-search) uses a separate SQLite FTS5 index.
- **Memory.** [`goat2-memory`](./crates/goat2-memory) stores notes in Markdown, indexes them with FTS5 and syncs them across devices over Pen 2. Optional local ONNX inference adds semantic search.
- **Repository map.** [`goat2-repo-map`](./crates/goat2-repo-map) extracts symbols and references with Tree-sitter for Rust, TypeScript/TSX, Swift, Kotlin, Go and Python. It uses PageRank to surface the most relevant files and definitions first.

### Progressive MCP and Code Mode

External agents connect to [`/mcp`](./crates/goat2-host-mcp). They discover capabilities with `goat_describe` and invoke them with `goat_call`. When enabled, Code Mode (`goat_run`) combines calls in sandboxed JavaScript. [`goat2-acp-mcp-bridge`](./crates/goat2-acp-mcp-bridge) connects agents that only speak MCP over stdio.

### Computer, browser and phone use

[`goat_screen_run`](./crates/goat2-host-screen) runs bounded [QuickJS cells](./crates/goat2-screen-cell) for screen tasks. A bot can inspect a desktop app, check a page in a browser or test a flow on a physical phone.

| Surface | Implementation |
|---|---|
| Desktop | [`goat2-host-cua`](./crates/goat2-host-cua) uses the pinned `cua-driver` helper. |
| Headless browser | The sandboxed [Rust DirectCDP backend](./crates/goat2-host-screen/src/direct_cdp/) controls Chromium and masks secrets in PNG captures before they leave the host. |
| Physical phone or tablet | [`goat2-phone`](./crates/goat2-phone) connects to the `agent-iphone` sidecar for iOS, iPadOS and Android without root or jailbreak. |

Bots can also receive messages through **Slack, Discord and Telegram**. [`goat2-host-channels`](./crates/goat2-host-channels) supports additional channels through pluggable sidecars.
Discord ignores messages from other bots by default. Operators using their own Discord bot can [allow direct questions from selected bots](./crates/goat2-host-channels/src/discord/BOT_MENTIONS.md) in specific channels or threads.

## Release channels & isolation

Each desktop channel has its own app identity, data directory and host port, so you can install them side by side.

| Channel | Status | Desktop App | Bundle ID | Data Directory | Host Port |
|---|---|---|---|---|---|
| **Nightly** | Early builds of new features | `GOAT 2 (Nightly)` | `si.goat.goat2.nightly` | `~/.goat2` | `3874` |
| **Stable** | **Available now** | `GOAT 2` | `si.goat.goat2` | `~/.goat2-release` | `3875` |
| **Dev** | Local source builds | `GOAT 2 (Dev)` | `si.goat.goat2.dev` | `~/.goat2-dev` | `3873` |

[GOAT 2 releases](https://github.com/goat-si/goat2-releases/releases) include update feeds and checksums. For host updates, the [verification policy](./crates/goat2-host-service/src/update/pq.rs) always requires an Ed25519 signature on `SHA256SUMS`. Stable requires **Ed25519 + ML-DSA-65**. Nightly can accept Ed25519 alone when the second key or signature is absent. See the [release guide](./docs/RELEASE.md) for verification steps.

## Explore the source

[Repository map](./docs/structure/00_map.md) · [Processes](./docs/structure/10_processes.md) · [Storage](./docs/structure/20_data.md) · [Wire protocol](./docs/structure/30_wire.md) · [Host crates](./docs/structure/41_host_crates.md) · [Design](./DESIGN.md) · [Decisions](./docs/DECISIONS.md)

<details>
<summary>Rust crates, TypeScript packages and build tools</summary>

### Rust

The [host](./crates/goat2-host) brings together the [wire contracts](./crates/goat2-contracts), [engine interfaces](./crates/goat2-engine-api), drivers and services described above. [Secret redaction](./crates/goat2-secret-redaction), [OS sandboxing](./crates/goat2-sandbox) and [parity tests](./crates/goat2-parity) live in separate crates.

### TypeScript packages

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
| [`packages/browser-core`](./packages/browser-core) | `@goat2/browser-core`: page scripts and password masking for browser control |
| [`packages/goat2-features`](./packages/goat2-features) | `@goat2/features`: compile-time feature manifest contract |
| [`packages/motion`](./packages/motion) | `@goat2/motion`: motion tokens and timing (pure TypeScript) |
| [`packages/channels-bridge`](./packages/channels-bridge) | Cloudflare Worker that relays channel webhooks to hosts |
| [`packages/shared`](./packages/shared) | `@goat2/shared`: shared helpers (usage, projects, QR codes, media) |
| [`packages/pen-protocol`](./packages/pen-protocol) | `@goat2/pen-protocol`: Pen wire and client (Noise, relay, tunnel) |
| [`packages/goat2-client`](./packages/goat2-client) | `@goat2/client`: the web and desktop client core (pure TypeScript); the native apps use `crates/goat2-client-core` |

See [`native/`](./native) for terminal integration, [`scripts/`](./scripts) for builds and checks, and the [structure index](./docs/structure/README.md) for a guided tour.

</details>

## Development

### Requirements

- **Node.js** `26.12.1` (see [`package.json`](./package.json))
- **pnpm** `12.14.0`
- **Rust** `1.95` (edition 2024, see [`rust-toolchain.toml`](./rust-toolchain.toml) and [`Cargo.toml`](./Cargo.toml))

Install dependencies with `pnpm install`. For web development, run the host and React UI in separate terminals. The host package has multiple binaries, so select `--bin goat2-host` when using `cargo run`.

```sh
cargo run -p goat2-host --bin goat2-host -- serve
pnpm dev:web                 # http://127.0.0.1:5733
```

For the Electron shell, use `pnpm dev:desktop`. See [Contributing](./CONTRIBUTING.md) and the [parity specifications](./docs/parity/README.md) before submitting a change.

<details>
<summary>Linux builds with glibc older than 2.38</summary>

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

</details>

### Build & test

```sh
pnpm typecheck                       # Typecheck all TypeScript workspace packages
pnpm check:ratchets                  # Enforce repository size, layer, and quality ratchets
pnpm --filter @goat2/web test        # Run web unit tests (Vitest)
cargo test --workspace --locked      # Run all Rust workspace tests
```

Do not introduce new god files (multi-thousand-line monoliths); keep new modules cohesive within `pnpm check:ratchets`. Existing ~1,000-line files are readable as-is and do not need mechanical splitting.

<details>
<summary>Looking for GOAT 1?</summary>

The [`dev` branch](https://github.com/goat-si/goat/tree/dev) and [GOAT 1 releases](https://github.com/goat-si/goat-releases/releases) remain available. To bring your projects and conversations into GOAT 2, follow the [import guide](./docs/user-guides/moving-from-goat1.md).

</details>

## Code signing policy

Windows release files are moving to Authenticode signing. Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- Committers and reviewers: [lidge-jun](https://github.com/lidge-jun)
- Approvers: [lidge-jun](https://github.com/lidge-jun)
- Only files built by this repository's GitHub Actions release workflow are signed: GOAT 2's own executables and the installer, plus the desktop app exe (Electron's launcher with GOAT 2's app written in) if SignPath Foundation allows it. Each release signing request needs the manual approval of an approver; third-party files keep their upstream form.
- Privacy: [https://trygoat.ai/privacy-policy/](https://trygoat.ai/privacy-policy/)
- Verify a download in PowerShell with `Get-AuthenticodeSignature <file>` (a signed file reports `Valid`, signed by `CN=SignPath Foundation`).

The full policy is in [docs/security/code-signing.md](docs/security/code-signing.md).

## Lineage & License

GOAT 2 is the ground-up Rust-hosted successor to **GOAT 1** ([`dev` branch](https://github.com/goat-si/goat/tree/dev)). Selected UI, forge, and shared runtime modules include MIT-licensed code derived from [T3 Code](https://github.com/pingdotgg/t3code) by Ping and GOAT 1. Per-module lineage and upstream attributions are tracked in [`docs/PROVENANCE.md`](./docs/PROVENANCE.md).

Shoutout to **Woonggi Min** ([@minpeter](https://github.com/minpeter)) for pioneering no-root physical iPhone control over CoreDevice userspace RSD and agent-ready phone-use ergonomics (`agent-iphone`), which inspired GOAT 2's physical iOS/iPadOS bridge and phone-use workflows.

MIT — see [`LICENSE`](./LICENSE). Third-party notices and attributions: [`NOTICE`](./NOTICE) and [`LICENSES/`](./LICENSES).
