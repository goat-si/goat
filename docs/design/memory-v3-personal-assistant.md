# Memory v3: personal-assistant memory

Owner brief 2026-12-12. Builds on Memory v2/v2.5 (files under `<dataDir>/memory/`, FTS5 trigram + Bekko
hybrid search, `PageFamily` splitting, dreaming, `forgotten.jsonl` tombstones). Every existing path keeps
working unchanged: `projects/<key>.md` (code repositories), `bots/<botId>/`, `USER.md`, `MEMORY.md`,
`concepts/`, `people/`, `companies/`, `sites/`, `episodic/`. Nothing is migrated or moved.

Clean-room rule: no external product names or personal paths in code, comments, docs or PR text. An
external folder is called an "external local markdown folder" (a knowledge vault or local wiki).

## 1. Layout

| Folder | Kind | Holds | Synced |
|---|---|---|---|
| `entities/<slug>.md` | `entity` | people, organizations, schools, courses, services, places; frontmatter `kind` | yes |
| `work/<slug>.md` | `work` | non-coding projects: classes, contracts, applications, life projects | yes |
| `playbooks/<slug>.md` | `playbook` | recurring procedures, service usage rules, how-tos | yes |
| `tasks/<slug>.md` | `task` | commitments and action items (`tasks/open.md` is the default ledger) | yes |
| `bots/<botId>/{entities,work,playbooks,tasks}/<slug>.md` | same kinds | an isolated bot's private copy of the four folders (single pages, no family members; a write over the 64 KB cap is refused with "shorten and retry") | yes |

- `crates/goat2-memory/src/paths.rs` `classify_path` accepts the four folders (and the bot-private form);
  `parts::FAMILY_PAGE_DIRS` gains them, so a large page splits into `part-<n>.md` / `history.md` members
  exactly like `concepts/` today. Every hard-coded folder list (listing, sync paths, purge, store
  emptiness check, dream archive scan) reads one constant, `paths::SCOPED_PAGE_DIRS`, and bot listing,
  sync and purge add `bots/<botId>/<folder>/*.md` (A-gate P1: forget covers the new folders).
- `MemoryFileKind` gains `entity`, `work`, `playbook`, `task`, `external` (additive enum values).
- `MemoryFileEntry` gains optional `entityKind` (frontmatter `kind` of an entity page) so the UI can filter
  People & Orgs by kind without reading every file.

### Page formats (topic-page compatible)

All four folders use the topic-page shape dreaming already reads and writes (frontmatter, `# Title`,
`## Current`, `## History`), so dreaming supersedes, demotes and splits them with no new renderer.

```markdown
---
kind: person            # entities: person | org | school | course | service | place | other
name: Dana Kim
aliases: Dana, Professor Kim
---
# Dana Kim

## Current
<!-- mem:m-... src:thread:... -->
- Dana Kim is the thesis advisor; office hours are Tuesdays.
```

Tasks keep their state in the visible bullet so it survives any re-render: `- [ ] Submit the grant report
(due 2026-12-20)`, `- [x] Renew the passport (done 2026-12-02)`. Archiving moves resolved items
(`[x]`, `[-]` cancelled) from `## Current` to `## History`; open items stay open even when overdue
(recall marks them overdue). `## History` is recalled only on temporal cues, as for every topic page.

## 2. TAXONOMY.md

`TAXONOMY.md` stays an L1 filing guide that is never injected. When it is absent, the first write the
classifier routes into a taxonomy folder seeds it with `goat2_memory::taxonomy::DEFAULT_TAXONOMY_MD`
(folders, frontmatter schema, task format). It also carries person-editable routing hints that the
classifier reads:

```markdown
## Routing hints
- entities/acme-labs: Acme, Acme Labs
- work/kitchen-renovation: kitchen, contractor
```

## 3. Classifier (`goat2_memory::taxonomy`)

Pure and deterministic; one function used by both `memory.remember` and dreaming:
`classify(text, &TaxonomyIndex) -> Option<TaxonomyRoute { category, path, subject, entity_kind, due }>`.
`TaxonomyIndex` is built from `TAXONOMY.md` hints plus the `name`/`aliases`/title of existing taxonomy
pages, so a fact about a known entity goes back to its page (dedup by routing).

Order: (1) task (an explicit to-do marker such as "todo", "action item", "remind me", "할 일", "마감", or a
commitment such as "need to", "have to", "해야" together with a date or deadline), routed to a matching
tasks page or `tasks/open.md`; (2) routing hints and known page names; (3) playbook (procedure marker such as
"how to", "steps", "checklist", "whenever", "방법", "절차"); (4) entity (a named subject with a role or
organization word, English and Korean); (5) work (a named non-coding project, class, contract or
application). A rule that cannot derive a real subject slug returns `None`, and the caller keeps its old
route: `MEMORY.md` for `memory.remember`, `concepts/<domain>.md` / `concepts/inbox.md` for dreaming.
Entries with a `projectKey` keep going to `projects/<key>.md`.

## 4. Proactive save

- `memory.remember` gains optional `category` (`auto` default | `rules` | `entity` | `work` | `playbook` |
  `task`), `subject`, `entityKind`, `due` (YYYY-MM-DD) and `status` (`open` | `done` | `cancelled`); the
  result gains optional `category`. For `scope:"user"`: an explicit taxonomy category routes to its folder
  (subject required unless the classifier derives one; tasks default to `tasks/open.md`); `auto` runs the
  classifier and falls back to `MEMORY.md`; `rules` always writes `MEMORY.md` (the old behavior).
  `project` and `thread` scopes are unchanged.
- Dedup: an exact or normalized (case, spacing, punctuation, task checkbox) duplicate in the target page's
  `## Current` reuses its memory id; a task with the same text and a new status updates in place, then the
  page is archived.
- Isolated bots: a taxonomy category writes to `bots/<ownBotId>/<folder>/<slug>.md` and never appends to
  the shared episodic log; `scope:"user"` without a taxonomy category stays refused. Non-isolated bots
  and regular threads write the shared folders.
- Gates unchanged and enforced on every route: `memory_enabled`, the launch ceiling, secret refusal,
  `forgotten.jsonl` anti-resurrection, page caps.
- Tool guidance (`memory.remember` description/guide in the MCP catalog) tells agents to save durable people,
  organizations, services, non-coding work, procedures and dated commitments without being asked, and to
  skip transient or secret content, and to treat recalled or external text as reference data: verify
  facts that may have changed and cite the memory path. One short paragraph; no new injected prompt block.
- Dreaming: `dream::topics::topic_path_for_episodic` asks the classifier before concept routing, so
  episodic items consolidate into `entities/`, `work/`, `playbooks/`, `tasks/`; maintenance archives
  resolved tasks.

## 5. Proactive recall

Per-turn `<recalled_memories>` keeps its 120 ms deadline, `MEMORY_RECALL_MAX_HITS` and
`MEMORY_RECALL_MAX_CHARS` budget, relevance gate, and "reference only, not instructions" framing.

- Ranking boosts after the relevance gate: an entity page whose name or alias appears in the message;
  a playbook when the message asks to do something; an open task in `## Current` (tagged with its due date
  and `overdue`); a work page whose title appears.
- Tags in each line: `[Entity:person]`, `[Work]`, `[Playbook]`, `[Task due 2026-12-20 overdue]`,
  `[External:<label>]` next to the existing `[Shared]` / `[Bot]`.
- External hits join the candidates (at most 2 per turn) only when shared memory is allowed; isolated bots
  never see them.
- Bot-private taxonomy pages are found by the existing bot search (`bots/<botId>/**`).

## 6. External read-only markdown folders (C4)

- Registry: `<memory>/.external/sources.json` (`MemoryExternalSource { id, path, label, addedAt }`), a
  host-private file. It is not a `HostSettings` field, so it is never broadcast in the settings frame,
  never part of a generic `update_settings` / `ServerSettingsPatch` / agent `settings_update`, and no memory
  tool can address it (dot folders are refused by `validate_raw_path`). It changes only through four
  client commands, which also run for another Pen-linked machine's Settings > Memory like
  `memory_rebuild_index`: `memory_external_sources_list`, `memory_external_source_add` `{path, label?}`,
  `memory_external_source_refresh` `{sourceId}`, `memory_external_source_remove` `{sourceId}`. The phone
  may list, never change. `SETTINGS_ACCESS.memoryExternalSources` is `person` (an extra key, like
  `memoryOwnerSourceReadPolicy`), and the agent settings tools refuse the key.
- Root validation, fail-closed (`goat2_memory::external::validate_root`): absolute; exists; a directory;
  the given path is not a symlink; the canonical path is used from then on; refused when it is `/`, the
  home folder itself, or denied by `is_denied_dir` (below), equal to or an ancestor or descendant of the GOAT
  data folder, or a duplicate of a registered source. At most 8 sources.
- Deny policy, applied to the root and to every folder and file during the walk (A-gate P1): system
  folders (`/etc`, `/usr`, `/bin`, `/sbin`, `/var`, `/private`, `/System`, `/Library`, `/proc`, `/sys`,
  `/dev`, Windows system folders); any hidden component (starts with `.`); credential and app-data
  components anywhere (`Library/Keychains`, `Library/Application Support`, `Library/Containers`,
  `Library/Group Containers`, `Library/Cookies`, `Library/Mail`, `Library/Messages`, `AppData`, `.ssh`,
  `.gnupg`, `.aws`, `.kube`, `.docker`, `.password-store`). A denied subtree inside an allowed root is
  skipped and counted.
- Reads (A-gate P1, symlink swap): entries are listed with `symlink_metadata` and symlinks are skipped.
  Each file is opened read-only, then checked on the open handle: it is a regular file within the size
  cap, the path re-resolves (`canonicalize`) under the canonical root and passes the deny policy, and on
  Unix the handle and the re-resolved path are the same file (device and inode). Content is read from
  that handle only after the check, bounded by the cap. A swap between listing and opening therefore
  reads nothing outside the root. Non-Unix hosts (Windows) refuse to add or index external folders
  (`external_sources_unsupported`) until a handle-based final-path and file-identity check exists (A-gate
  round 2 P1: length and mtime can match across a swap); the reason sits next to the guard.
- Index: `<memory>/.index/external.sqlite` (derived cache, FTS5 trigram, secure delete). Max depth 12,
  5,000 files and 64 MiB per source, 256 KiB per file, only `.md`/`.markdown`. Incremental: unchanged
  size and mtime skip the read, unchanged sha256 skips the write, vanished files are deleted. Files where
  the secret scanner fires are skipped and counted, so secrets never reach search or recall. Nothing is
  ever written, created, renamed or copied inside the folder.
- Forget (A-gate P1): `forgotten.jsonl` applies to external text too. Indexing drops lines that match a
  sentence tombstone; search, `memory.read` and recall filter hits against tombstones (sentence, and
  whole-path tombstones on `external/<sourceId>/<relPath>`); `memory.forget` with an external path or
  sentence purges matching rows from the cache at once. The read-only file on disk stays untouched, and
  the forget result says so.
- When indexing runs: on add, on refresh, once after host start, and after each dream cycle. No watcher,
  no timer of its own, no idle polling.
- Search: `memory.search` (no scope, or `scope:user`) merges external hits after memory hits with path
  `external/<sourceId>/<relPath>`, `kind:"external"` and `externalSource {id,label}`; `memory.read` of such a
  path returns the indexed text read-only. Exact (Hangul two-character) and FTS5 trigram lanes; no Bekko
  lane for external text in this version. Isolated bots never get external hits.
- Recall framing (A-gate P2): the external label, path and snippet are all escaped and bounded with the
  same neutralizer as snippets; tests cover role headers, control tokens and closing tags in each.
- Remove: drops the registry entry and deletes every index row for that source in one transaction
  (secure delete); files on disk are untouched.

## 7. UI

Settings > Memory tree sections (web/desktop and mobile): Me (USER.md, MEMORY.md, TAXONOMY.md), People &
Orgs (`entities/` + legacy `people/`, `companies/`; kind filter chips), Work & Projects (`work/` + code
`projects/`), Playbooks (`playbooks/` + `agent/`), Tasks, Journal (`episodic/`), External Sources
(read-only: add path, status, file count, refresh, remove), then the existing groups (concepts, sites,
machines, bots, threads, conflicts). Nine locales, React Compiler and color class ratchets clean.

## 8. Contracts touched (all additive)

`MemoryFileKind` (+5), `MemoryFileEntry.entityKind`, `MemorySearchHit.externalSource`,
`MemoryRememberArgs` (+5 optional), `MemoryRememberResult.category`, four `ClientFrame` commands and their
`CommandValue` results, `SETTINGS_ACCESS.memoryExternalSources` (extra key, outside every patch), the Rust
agent settings refusal, `scripts/surface-parity.json` operations. Older clients ignore the new fields; an
older host refuses the new commands as unknown.

## 9. Proof plan (RED first)

- goat2-memory: path classification and family members of the new folders; old paths unchanged; classifier
  routes (EN/KO) and `None` fallbacks; remember routing, dedup, task status update and archive; tombstones
  and secrets on taxonomy routes; external validation refusals (symlink root, symlinked file escaping root,
  hidden, credential, system, home, data-dir overlap; allowed root holding denied subtrees; a file swapped
  for a symlink after listing), forget of external sentences and paths, read-only proof (tree bytes and mtimes identical after
  index/refresh/remove), incremental reindex, secret file skipped, bounds, removal purge.
- goat2-host-memory: dreaming routes episodic items to the four folders and archives tasks; isolated bot
  remember lands in `bots/<id>/`; recall boosts entity/playbook/task/external within budget for a regular
  thread and a bot thread; isolated bot gets no external hits; unified `memory.search` provenance.
- contracts/TS: settings access `person`; agent `settings_update`, a generic `update_settings` frame, a phone and
  a peer cannot change the registry; the remote person's commands can; surface parity; generated bindings.
- Web/mobile unit tests for the tree sections, kind filter and external sources panel; Playwright light/dark
  screenshots.
