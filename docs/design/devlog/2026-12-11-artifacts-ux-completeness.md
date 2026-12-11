# Artifacts UX and lifecycle completeness (2026-12-11)

Lane: Artifacts UX and lifecycle. Base: `origin/goat2` at `bd88d646c7`. Class: C4 (public wire contracts,
store schema migration, phone policy, peer forwarding) with C2 UI slices on top.

## Problem

People could view artifacts and pin versions, but they could not rename, star, edit, delete or save an
artifact back to a project from any UI. Phones and the hosted web stopped at "use the desktop" for every
change, and the lists needed one `artifact_get` per row to show pins.

## Contract (written first, locked before the slices)

`ArtifactRecord` gains three optional fields, all omitted by older hosts:

| Field | Meaning | Wire when unset |
|---|---|---|
| `starred` | the person's bookmark on the whole artifact, apart from version pins | omitted (reads false) |
| `versionCount` | versions kept now, pinned and rolling | omitted (unknown) |
| `pinnedCount` | kept versions that are pinned | omitted (reads 0) |

New UI commands on the closed `ClientFrame` union, each with optional `machine`:

| Frame | Fields | Answer (`command_result`) |
|---|---|---|
| `artifact_delete` | `artifactId`, `expectedVersion` | `artifactDeleted` {artifact, replayed} |
| `artifact_rename` | `artifactId`, `title` | `artifactDetail` |
| `artifact_update` | `artifactId`, `expectedVersion`, `text` | `artifactWrite` |
| `artifact_set_starred` | `artifactId`, `starred` | `artifactDetail` |
| `artifact_save_to_workspace` | `artifactId`, `version?`, `threadId`, `path`, `overwrite?` | `artifactSaved` {artifactId, version, path, bytes, overwritten} |

Rules:

- Rename trims, keeps 1-200 characters (`ARTIFACT_MAX_TITLE_CHARS`), refuses control characters, adds no
  version, bumps `updatedAtMs` and publishes `artifact_updated`.
- Star adds no version and leaves `updatedAtMs` alone (starring does not reorder "Updated"); it publishes
  `artifact_updated`. Stored in a schema v4 column `artifacts.starred`.
- Delete goes through the existing `ArtifactStore::delete` with `expectedVersion`, the hold check and the
  UI request ledger; it publishes `artifact_updated` with `deleted: true`.
- Update is a full-text replace through the existing `ArtifactEdit::Replace` with `expectedVersion`
  (`version_conflict` when stale).
- Save to workspace resolves the roots of `threadId` the way `artifact_promote` does, refuses absolute
  paths, `..`, any link on the way, `.git`, and an existing file unless `overwrite`
  (`conflict` / `file_exists`); it writes through a temporary file and a rename. Local UI only.
- Phone and hosted web: delete, rename, restore, update and set_starred on this host need
  `orchestration:operate`; save_to_workspace and every `machine: Some` form stay local UI only.
- Peer RPC forwards all five, with closed field lists, under the existing artifacts thread command kind.
- MCP gains `artifact.rename` so agents and people share the same rename.

## Slices

1. Contracts and generated TypeScript (lead): this file's contract, fixtures, `goat2-contracts` tests.
2. Rust host (store v4 migration, host-core UI commands, MCP rename, peer validation and forwarding,
   phone policy, surface parity), red-first tests.
3. Web and desktop: shared feed, api helpers, Studio filters and bulk actions, viewer action bar, inline
   edit and conflict recovery, version banner, sidebar shelf, palette and shortcuts, i18n.
4. Mobile: client-runtime methods, full-screen viewer with a bottom action bar, list filters and row
   actions.

## Progress

- Contract written and locked; three slices (Rust host, web, mobile) built on it, then a web continuation and a
  web polish pass after the lead's visual audit.
- `origin/goat2` merged once (`233a0f52b8`): upstream had moved the UI artifact commands to
  `crates/goat2-host-core/src/core/commands/artifact_ui.rs` and the MCP handlers to `goat2-host-mcp-dispatch`; the
  lane's arms, `save_refusal` and MCP `artifact.rename` were carried into those homes.
- Independent review of `2601e6e01f` (one round): APPROVE, no P0/P1; both P2 findings fixed with tests before the PR.

## Decisions during the build

- **Save to workspace on Windows is refused** (`unsupported_platform`). The Unix path opens every folder
  relative to the held workspace handle (`openat`, no link following) and publishes from a temporary file. A
  Windows path that checks a folder and then writes by name would let a folder swapped in between redirect
  the write, so the host refuses until an anchored Windows write exists.
- **Names another system reads as `.git` are refused everywhere**: a trailing dot or space, `git~N`, and a
  colon (an NTFS stream), besides `.git` in any case, `..`, absolute paths and links.
- **A save without overwrite publishes with link-then-unlink** of the temporary file. A rename would replace a
  file that appeared in between; a link fails instead, so nothing is clobbered. `overwrite` uses rename. A
  volume without hard links refuses the save.
- **Save refusals carry a stable reason**: `file_exists` (conflict), `invalid_path`, `no_workspace`,
  `unsupported_platform`, `write_failed`.
- MCP `artifact.rename` is listed in the catalog, the agent instructions, the instruction catalog groups and
  the engine tool inventory.
- **The Studio shortcut is `artifacts.open` on mod+alt+l**, a remappable keybinding command. Mod+Shift+A is
  `composer.mode` everywhere outside a terminal, so taking it would have broken an existing binding.
- **A conflicting edit never re-bases silently.** After `version_conflict`, Open latest shows the latest text beside
  the draft; Save stays disabled until the person picks Use latest or Keep my draft over vN (review P2).
- **A complete re-list tombstones what it no longer lists**, so a viewer open on an artifact deleted while the client
  was away closes into the deleted state; a re-list cut short by the page cap tombstones nothing (review P2).
- **Mobile loads the share module on use**, keeping `expo-sharing` out of app start.

## First-failing evidence

| Behaviour | First failing proof |
|---|---|
| v3 store upgrades to v4 | `no such column: starred` before the migration |
| version and pin counts on records | `left: None, right: Some(1)` |
| phone delete under operate scope | refused as local UI only before the policy change |
| peer forwarding of the new frames | closed-frame refusal of `artifact_delete` |
| WS rename reaches the store | `not an artifact command` |
| MCP `artifact.rename` | `unknown_path` |
| Windows aliases of `.git` refused | `.git./config` was written |

Where a test was written with its code, a deliberate break (applied, run, reverted) proved the test catches a
regression: rename without title validation, star as a no-op, star bumping the updated time, and `.git`
allowed each made their test fail. Dropping the overwrite guard or the first `..` check did not, because the
link publish and the component walk enforce the same rule a second time.

Two mobile test files fail identically on the base `bd88d646c7` (`threadActivity.test.ts`, the media
generation fold, and `thread-settings-sheet-state.test.ts`); this lane touches neither them nor their
imports.

## Verification

All on `6f8ebf69f1` (the final head adds only this devlog):

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy` on the 11 changed crates and `goat2-host`, `--all-targets -D warnings` | clean |
| `cargo test` on the 11 changed crates | 4387 passed, 0 failed, 4 ignored |
| `cargo test -p goat2-host` artifacts_ws, artifacts_mcp, remote_thread_view, artifacts_render, artifacts_store_switch | 81 passed, 0 failed, 1 ignored |
| `pnpm -r typecheck` | clean |
| web unit suite (`2601e6e01f`, before the two review fixes) | 6931 passed, 1 skipped |
| web artifact, shortcut and keybinding tests (final head) | 161 passed |
| Playwright `e2e/artifacts.spec.ts`, `e2e/artifacts-lifecycle.spec.ts` | 28 passed |
| `pnpm --filter @goat2/client test` | 1931 passed |
| client-runtime `session.test.ts` | 27 passed |
| mobile unit suite | 8778 passed, 1 skipped |
| `pnpm check:ratchets`, `check:parity`, `check:i18n` | clean |
| `check-layers.py`, `check-discipline.ts origin/goat2 HEAD` | ok, 0 findings |

`checkpoint_stop_tests::a_run_stopped_after_editing_files_keeps_its_turn_diff` failed once under load in an
earlier run (a stop racing a completing run) and passed alone and in the final run; this lane does not touch it.

NOT RUN: Windows save-to-workspace (refused by design; the Windows cross-check of `goat2-host-assets` needs the
Windows SDK headers this Mac lacks, so CI's Windows check covers compilation). iOS simulator and Android emulator
proof of the mobile viewer (the paired-host seed has no artifacts yet; the coordinator captures it). Full
`goat2-host-device` tests (not run on this machine by rule). Packaged-app run against a live host.
