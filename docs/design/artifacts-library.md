# Artifact library: 100,000 artifacts on one host

Builds on the [store](./artifacts-p1a.md) and the [socket commands](./artifacts-p1d.md). `artifact_list` answers as
before, archived artifacts included.

## Commands

All take `reqId`, `clientRequestId` and an optional `machine`. A host serves them when `host_status.artifactLibrary`
is true, and forwards them to another machine when `host_status.remoteArtifactLibrary` is true. The other machine
needs the peer capability `ui_thread_control.artifact_library/1`; without it the caller gets `remote_outdated` and
nothing is sent.

| Frame | Arguments | Answer |
|---|---|---|
| `artifact_query` | `view`, `query`, `in`, `kind`, `purpose`, `projectId`, `threadId`, `sourceKind`, `sort`, `limit` (1 to 60, default 40), `cursor` | `artifactQuery {items, nextCursor?, revision, indexing?}` |
| `artifact_facets` | the same filters | `artifactFacets {total, byView, byKind, byPurpose, byProject, revision, indexing?}` |
| `artifact_previews` | `versionIds` (1 to 40) | `artifactPreviews {previews}`, at most 2 KiB of text each |
| `artifact_set_archived` | `artifactId`, `archived` | `artifactDetail` |
| `artifact_set_purpose` | `artifactId`, `purpose` (null returns to the rule) | `artifactDetail` |
| `artifact_mark_opened` | `artifactId` | `artifactDetail` |

- Views: `all`, `opened` and `starred` leave archived artifacts out; `archived` shows only those.
- `sort: updated` is the view's own recency: opened time in `opened`, archive time in `archived`, updated time in the
  other two. `created` is newest first, `title` goes from A to Z. Ties are broken by artifact id.
- A title search needs every word, in any order, as a part of the title. Case, width and Unicode composition do not
  matter.
- A cursor carries a hash of its filters and sort. With others it is refused as `invalid_request`.
- `revision` changes with every change to the store. Compare it for equality only.
- Each facet list leaves its own filter out, so its counts say what another choice would show.
- The three changes keep `updatedAtMs`, make no version and publish `artifact_updated`.
- Phones need `orchestration:read` for the reads and `orchestration:operate` for the changes.

## Storage

Schema 5 adds the columns, one covering index per order or leading filter, and `store_totals`, a single row that
triggers keep current in the transaction of every change. A query names its index with `INDEXED BY`, so it cannot
fall back to a scan with a sort. Before the migration the database is copied to
`artifacts.sqlite.pre-v5.bak`; if the copy fails, the migration does not run. An older build refuses a schema 5
database, and the copy is what it can open.
