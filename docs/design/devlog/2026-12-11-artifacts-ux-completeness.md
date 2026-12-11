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

- Contract written; `cargo test -p goat2-contracts` run after bless (see Verification).

## Verification

Filled in as each gate runs on the exact head.
