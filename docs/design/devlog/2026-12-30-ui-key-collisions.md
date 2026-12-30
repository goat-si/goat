# UI key collisions on the Web and in GenUI cards

## Goal
A list or a set of slots on the Web never gives two siblings one React key, a GenUI card never repeats an identifier
inside one list, and a lint rule stops the known shapes from coming back. This is Lane 1 of the key collision audit.
Android and iOS have their own lanes.

## Baseline & Audit Evidence
Audit commit `204e1710d3fad841c77f9ff73c922c7304b53927`, work based on `43961994af5dbfb749d2d20af9c67c7926808e60` (2026-12-30).

- Observed: with assignees and a milestone on a pull request, removing the reviewers row on a refresh left three
  assignees rows on screen (`apps/web/src/forge/V1PullRequestDetailSurface.tsx:574`, both rows had one key).
- Observed: a whole and a cut-off `thread.send` to one thread on one machine gave two cards with one key, in TypeScript
  and in Rust.
- Observed: an environment theme with the id of a built-in theme gave the palette picker two tiles for that id.
- Observed: the search status stayed in the command palette after it switched to file search.
- Inferred from code: the breadcrumb, skill result, stale review draft and file change keys.

## Decisions
- **Thread cards.** A mention joins the card of the same machine first and only then a looser match. Widening the match
  alone still left two cards with one key when a cut-off send that names no machine came first. An independent audit
  tried 216,000 three-item sequences: 24,538 gave a repeated key before and none after.
- **GenUI scope.** Node ids are unique per children list, which matches the mobile validators. The codes are
  `duplicate_node_id`, `duplicate_tab_id`, `duplicate_column_key` and `duplicate_option_value`. Rust and TypeScript replay
  `crates/goat2-contracts/src/genui/unique_vectors.json`.
- **Stored GenUI cards.** The host validates cards again when it replays a thread. A stored card that repeats a value inside
  one list now shows the blocked notice. One id used in two tabs still renders.
- **Environment theme.** The picker leaves out an environment theme whose id belongs to the default, a built-in or a saved
  theme, because the palette lookup can never reach it. The stored record stays whole for the review bar.
- **Save preset.** Saving the same agent theme again replaces its preset, as before. The new id skips the agent theme's own
  id and presets with another name.
- **Lint rule.** `goat2/no-ambiguous-react-keys` is an error for the whole repository, without exceptions. It leaves `??`
  fallbacks alone: all 14 in the repository stand for a missing typed id.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/ui-key-collision-web-genui-oxlint` | Lane 1 | Web, GenUI contract, lint rule | see the pull request |

## Verification Proofs
Every new test failed on the old code first: pull request detail (3 rows instead of 1), palette status, both appearance
cases, the GenUI vectors in Rust and TypeScript, and the thread card vectors in Rust and TypeScript.

- The lint rule on the four original files -> one finding each. `pnpm lint:oxlint` on the repository -> exit 0.
- `@goat2/oxlint-plugin` test -> 249 passed. `@goat2/client` test -> 3,340 passed. Affected web tests -> 1,930 passed.
- Typecheck of the plugin, the client and the web app -> exit 0.
- `cargo test` for goat2-contracts, goat2-client-core, goat2-client-rich and goat2-host-kit -> passed. The GenUI tests of
  goat2-client-ffi, goat2-host-core and goat2-host-ws -> passed.
- goat2-host-skills -> its folder watcher tests fail on the machine used, a different set in each run, with and without this
  change. The other tests pass, the GenUI guide test included.
- `check:ratchets`, `check:parity`, `check:frontend` -> passed.
- NOT RUN: the whole web test suite, browser tests, a packaged app, Linux and Windows.

## Open Gaps
- The Android and iOS stand-ins for the thread card rules (`TurnThreadsStandIn.kt`, `CrossThreadCoreStandIn.swift`) keep the
  old match. They serve tests without the Rust library. The two new cases sit in their own section of the shared vectors
  until the stand-ins follow.
- The lint rule cannot see spread props, `??` fallbacks or private helpers called outside a list.
