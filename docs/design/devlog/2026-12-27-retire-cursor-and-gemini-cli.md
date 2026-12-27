# Retire Cursor and Gemini CLI

## Goal
GOAT no longer runs, installs, updates, scans or offers two providers: Cursor (the CLI driver and the
`cursorCloud` entry) and Gemini CLI (the ACP registry agent `gemini`). Less code and a smaller host.
Chats saved with either one still list, open and read. A new run on one ends with a sentence that names it.

## Baseline & Audit Evidence
Baseline `2d0452f744f` (2026-12-27). Observed by search on that commit:

- Cursor had a crate (`crates/goat2-engine-cursor`, 12,804 lines in 36 files), a factory in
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

## Audit
The `gpt-6.1-terra` xhigh review used both rounds. It read round 1 at `cdc8445ba4a` and round 2 at `fef38e3daab`.

| Round | Finding | Fix |
|---|---|---|
| 1, P1 | A reply from an older host that names `cursorCloud` or `cursor` failed to decode as a whole | Replies accept the retired names, requests refuse them |
| 2, P1 | An ACP account saved with the agent id `gemini-cli` or `geminiCli` could still get an engine | One list holds every saved id, and the registry index and the start check both read it |
| 2, P1 | A saved Cursor choice for background text went to another provider without a word | It is refused, and a git action says to choose another text generation model |

Each fix has a test that failed before it. No reviewer has read the two round 2 fixes, the changes after them or the
merge of `goat2`.

The lane's own tests caught one more. Dropping Cursor from the Google data policy turned the block on a saved Cursor
account into a consent prompt. The block is back, with its assertions.

- **Text generation differs from other missing providers.** They keep their fallback (#4245). A retired one is refused,
  because it can never come back and the person should choose where their text goes.
- **Merge of `goat2` at `d0a2e3c6f5b`.** Aside and the removal of the Go Pen stay. The ACP hook
  `child_sessions_are_subagents` stays too, because registry agents use it now.

## Size
Against `goat2` at `d0a2e3c6f5b`, without `docs/`: 322 files changed, 1,286 lines added, 17,330 deleted, 47 files gone.

| Part | Added | Deleted |
|---|---|---|
| Rust crates and Cargo files | 807 | 16,261 |
| Web, packages, scripts, README | 412 | 762 |
| iOS and Android | 67 | 307 |

The `goat2-engine-cursor` crate alone was 12,804 lines in 36 files. `Cargo.lock` goes from 738 packages to 737. No
dependency was added and no ratchet ceiling was raised.

The release `goat2-host` at `bde31cd3f31`, before the merge, is 326,215,224 bytes on Linux x64.

