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
- A content search (`in: content`) looks at the latest version only. Every word must be the start of a word in the
  text, so 배포 finds 배포했습니다 but 했습 does not. Results keep the page's sort order; there is no ranking. `indexing: true`
  means older artifacts are still being indexed and may be missing. Of more than 16 words, only the 16 longest count.
- A cursor carries a hash of its filters and sort. With others it is refused as `invalid_request`.
- `revision` changes with every change to the store. Compare it for equality only.
- Each facet list leaves its own filter out, so its counts say what another choice would show.
- The three changes keep `updatedAtMs`, make no version and publish `artifact_updated`.
- Phones need `orchestration:read` for the reads and `orchestration:operate` for the changes.

## Purpose

One of `report`, `plan`, `design`, `guide`, `app`, `visual`, `code` and `other`. A person's choice
(`artifact_set_purpose`) wins over an agent's (`artifact.create` with `purpose`), and an agent's over the rules. The rules
look at title words in English and Korean first, then at the kind, then at whether an HTML page has a script and
something to operate. They run again on an update, a rename and `purpose: null`, and only while nobody chose.

## Storage

Schema 5 adds the columns, one covering index per order or leading filter, the content index (FTS5, `unicode61`,
prefixes of 2 and 3), summaries of at most 2 KiB, and `store_totals`, a single row that triggers keep current in the
transaction of every change. A query names its index with `INDEXED BY`, so it cannot fall back to a scan with a sort.
Before the migration the database is copied to `artifacts.sqlite.pre-v5.bak`; if the copy fails, the migration does not
run. An older build refuses a schema 5 database, and the copy is what it can open.

A host keeps 100,000 artifacts and 10 GiB of compressed text. A person can set 1 to 1024 GiB
(`artifactStorageLimitGiB`). A lower limit refuses new text and deletes nothing. The warning starts at 80%.

The index covers the first 256 KiB of readable text; scripts, styles and markup are left out. Deleted and replaced
words stay in SQLite's index segments until the sweep merges them. A text deleted while a merge runs may wait for the
next sweep.

The limit counts compressed text only. The index comes on top of it: about twice the compressed size for ordinary
Markdown, and up to about 1 MiB for one artifact. Below 512 MiB of free disk space new artifacts are refused and the
backfill waits.

## Sweep

Open handles only what writers that died left behind. Everything that needs the whole store runs afterwards in small
steps with pauses, and again once a day: reference counts, files no row names, storage files of deleted artifacts, the
totals, purposes by the current rules, missing index documents, and the merge that drops deleted words. A step that
fails is skipped until the next sweep, and an artifact whose text cannot be read for the moment is neither filed nor
indexed until then. Changes the sweep makes move `revision` but publish no `artifact_updated`.

## Agent tools

`artifact.create` takes `purpose`. `artifact.list` takes `query`, `in`, `purpose`, `view` and `sort`; with any of them it
answers a library page (`limit` up to 60), without them it answers as before. What a thread may see does not change.
