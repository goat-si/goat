# GOAT 2

Bot-first, lightweight rewrite of [GOAT](https://github.com/goat-si/goat). Code lifted from goat
origin/dev is tracked in [docs/PROVENANCE.md](docs/PROVENANCE.md). GOAT 2 includes MIT-licensed
code from T3 Code (see [NOTICE](NOTICE) and [LICENSES/T3-Code-MIT.txt](LICENSES/T3-Code-MIT.txt)).

- People see bots first; worker threads fold under each bot and open the existing coding view.
- Every run carries a **runtime stamp**: which CLI (and its version at run start), model, machine,
  account, permissions and workspace. See `packages/runtime-stamp`.
- Official CLIs are the engines (codex, claudeAgent, cursor, opencode, antigravity, pi, grok, muse,
  ACP registry, ...). Avatars show the real provider mark as a bottom-right chip.
- Lightweight: no transcript copy in the DB, engine host separate from Electron main.

## Layout

```
apps/desktop          Electron shell (windows + in-app browser only)
crates/goat2-host     engine host (Rust, separate process)
apps/web              React UI: BotHome (Roster | Chat | Overview)
packages/contracts    subset of goat's @goat/contracts (effect/Schema)
packages/provider-icons  real provider marks from goat + ProviderChip
packages/runtime-stamp   RuntimeStamp schema (new)
docs/                 PRD, provenance
```

## Run

```sh
pnpm install
pnpm typecheck
pnpm dev:web      # http://127.0.0.1:5733
cargo run -p goat2-host   # prints the ready line; GET /health
```

Design workflow: [docs/PAPER.md](docs/PAPER.md). Live: https://goat2.lidgeai.com/
