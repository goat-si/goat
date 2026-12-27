# Retire Cursor and Gemini CLI

## Goal
GOAT no longer runs, installs, updates, scans or offers two providers: Cursor (the CLI driver and the
`cursorCloud` entry) and Gemini CLI (the ACP registry agent `gemini`). Less code and a smaller host.
Chats saved with either one still list, open and read. A new run on one ends with a sentence that names it.

## Baseline & Audit Evidence
Baseline `2d0452f744f` (2026-12-27). Observed by search on that commit:

- Cursor had a crate (`crates/goat2-engine-cursor`, 12,804 lines in 37 files), a factory in
  `crates/goat2-host-engines/src/engine/sdk.rs`, recipes, fleet-update rows, a usage scanner, a doctor audit,
  parity recordings, and entries in the web, iOS and Android apps.
- Gemini CLI had no driver of its own. It was the ACP registry agent `gemini`, plus a usage scanner, a doctor
  audit and icon aliases.
- `cursorCloud` was a name with no driver behind it.
- `EngineDriver` (`crates/goat2-contracts/src/card.rs`) is a closed enum in saved threads, so its `cursor` value has
  to stay or old threads would not load.

## Plan

| Layer | What goes | What stays, and why | Proof |
|---|---|---|---|
| Contracts | `cursorCloud` in `CloudAgentProviderId` (an open enum) | `EngineDriver::Cursor`, ledger `cursor` / `gemini`: saved records | contract tests, regenerated TypeScript |
| Engines | Cursor crate, factory, flags, retired switch, two ACP hooks only Cursor used | Grok and its `cursor.com` cloud links | `engine::sdk` tests |
| Registry | agents `cursor` and `gemini` dropped when the index is read | every other agent | `retired_agents_are_dropped` |
| Providers | recipes, text-model tables, account rules | saved accounts stay in the file, unlisted | `threads_of_retired_providers_stay_readable_and_refuse_new_runs` |
| Usage | both log scanners | totals already in the ledger | `history_of_retired_providers_outlives_their_scanners` |
| Fleet and doctor | update rows, version feed, hook audit | Antigravity's `GEMINI.md` audit | service and doctor tests |
| Parity | Cursor recordings, flavor and probe | Claude, Antigravity, Grok, Pi | `provider_matrix` |
| Web and desktop | cards, pickers, cloud entry, icon, text in every language | names for old chats, "Open in Cursor" editor, Cursor Origin git hosting | web and package tests |
| iOS and Android | icon, aliases, account and usage rows | names for old chats, generic icon | glyph and name tests |

## Decisions
- **Refuse at the start of a run.** `Providers::startable` answers for a retired account before it looks at whether the
  account is on, so the person reads why and what to do.
- **Drop the registry agents where the index is decoded.** Search, install and launch all read that one list.
- **Stop scanning, keep counting.** A log file nobody discovers any more moves to the ledger's archive with its totals.
- **A command a person adds by hand still runs**, also when it is `gemini --acp`. For that reason GOAT still removes an
  inherited `GEMINI_CLI_TRUST_WORKSPACE` from the agents it starts.
- **Outside tools keep their names.** Cursor or Gemini CLI connecting to GOAT as an MCP client is not a provider.
