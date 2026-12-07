# Memory v2.5 Phase 2 UI: readable Memory tree and reader (MEM-V25-P2-UI)

Lane: `goat2_mem_v25_p2_ui`, base `4e4150eea7` (origin/goat2). Follows Phase 1 #4280 (`fb6fe139a9c`).
Scope: TS/UI only (apps/web Settings > Memory, the web fake host, apps/mobile host memory browser).

## Baseline (measured on 4e4150eea7, throwaway jsdom probe)

- Read mode renders host frontmatter as `<hr>` plus a setext H2 reading `id: 01JE9… kind: people title: Jun`,
  and every `<!-- fact:… -->` metadata comment as literal visible text above its bullet.
- Edit mode (TipTap codec) is not lossless on an untouched round trip of a host-format page:
  `---\\nid: …\\n---` becomes `---\\n\\nid: …\\n\\n---` (frontmatter no longer parses), and a blank line is
  inserted between every `<!-- fact:/mem: -->` comment and its bullet (the host's dream parser needs the bullet
  on the next line, `crates/goat2-host-memory/src/memory/dream.rs` mem-block parse).
- Web tree already leads with `entry.title` (Phase 1). The new-page slug keeps only ASCII and Hangul
  (`[^a-zA-Z0-9._\\-\\u3131-\\uD79D]`), so Japanese, accented Latin, etc. collapse to `-`; the host
  `validate_slug` accepts any Unicode letter/digit plus `-_.`.
- Mobile `HostMemoryBrowser` lists `entry.path` / file names only and shows raw `content` in the reader.

## Plan

1. Pure reader model `apps/web/src/settings/memory/memoryReaderModel.ts`:
   `prepareMemoryReadView(content)` -> `{ body, frontmatter, title }`. Removes a leading YAML frontmatter block and
   every HTML comment outside fenced code (whole-line and inline), collapsing blank-line runs it creates.
   `parseMemoryFactMeta(comment)` reads `observed:`, `src:`, `superseded:` from `fact:/mem:/e:` comments.
2. `extractMarkdownSectionLines` (Current/History lists) attaches the preceding comment's meta to the next bullet
   and strips inline comments from the line text. Lines show subtle neutral badges (observed date, source,
   superseded) with i18n aria/tooltip labels.
3. `MemoryFileView` Read mode: header leads with the human title (prop `entry` from the tree list, else
   frontmatter `title`/`name`), path in small mono below; markdown body renders the cleaned body.
   Edit mode keeps receiving `file.content` untouched.
4. Codec (`memoryMarkdownCodec.ts`) lossless for host metadata: frontmatter becomes a code block with language
   `frontmatter` serialized back to `---\\n…\\n---`; a paragraph that is only HTML comment line(s) joins the next
   block with a single newline, and a heading followed by such a comment paragraph joins with one newline. Test:
   host-format page round-trips byte-identical through a real TipTap `Editor`.
5. New page slug: Unicode letters/digits/marks (`\\p{L}\\p{N}\\p{M}`) plus `._-`, NFC-normalized, matching
   `goat2_memory::paths::validate_slug`.
6. Fake host: `memory_list_files` derives `title`/`summary` like the host (frontmatter title/name, first H1, first
   fact line) and a fixture with fact comments + opaque file name, so dev mode and screenshots show the real UX.
7. Mobile: `HostMemoryFileEntry` gains optional `title/subtitle/summary`; rows lead with title, file name second;
   reader header shows the title and the body is the cleaned text (local copy of the small pure helper: mobile
   cannot import apps/web).
8. i18n: new keys in all 9 web locales (`settings.memory.json`); mobile strings via `gt()` source strings.

## Verification plan

- Unit: reader model, section-line meta, codec byte-identical round trip, tree title/fallback (existing),
  MemoryFileView hides comments/frontmatter in Read and editor receives raw content, slug Unicode, mobile rows/reader.
- `pnpm --filter web typecheck`, mobile typecheck, `pnpm check:ratchets`, `pnpm check:i18n`,
  `scripts/check-discipline.ts`, affected web + mobile vitest.
- Screenshots of the reader before/after via the fake host, uploaded with `scripts/pr-assets.ts`.


## Plan audit (Terra gpt-6.1-terra xhigh, thread thr_0ce273ee381be1867ba8c3370ffaa435)

REQUEST_CHANGES with three P1s, all taken into the build:

- Editing could still rewrite images, emphasis and spacing elsewhere in the file. Fix: block-level source
  preservation (`createMarkdownSourceMap` / `serializeEditorMarkdown`): an unchanged document saves the original
  bytes; blocks whose canonical form still matches keep their exact source and spacing (LCS alignment); only edited
  or new blocks are re-serialized. Image syntax stays literal text in the editor (nothing loads). Conflict
  "load theirs" rebuilds the map; an edit that lands before TipTap's timer-based `create` maps the doc it started from.
- Slug must match `validate_slug` exactly: `memoryPageSlug.ts` (NFC, `\\p{Alphabetic}`/`\\p{N}` like Rust
  `is_alphanumeric`, `-_.`, dot trim, 120-byte cap, Windows device names).
- Badges only in Current/History would miss episodic/L1 pages and mobile: badges come from a remark plugin on the
  mdast tree (any page, inline or block comments, code untouched); mobile does the same line based.

## Build (commit 948c6e1705)

- `memoryReaderModel.ts` (frontmatter split, title, `remarkMemoryMetadata`), `MemoryFileView` header leads with the
  host/frontmatter title and the path in small mono, body hides frontmatter/comments, `li` renders fact badges
  (aria-labelled; no native `title`, per the `native-title-tooltips` ratchet).
- Fake host serves `title`/`summary` like the host; two fixtures with opaque names and fact comments.
- Mobile: rows lead with `title`, file name second; reader header title + path; body without frontmatter/comments,
  fact badges; 3 new strings in all 9 mobile catalogs. 3 new web keys in all 9 web locales.
- `apps/web/e2e/settings-list-detail.spec.ts` finds the MEMORY.md row by `data-memory-file-item` (its accessible
  name now starts with the title).

## Verification (on 948c6e1705)

- `apps/web` vitest unit `src/settings/memory src/host/fakeMemory src/settings/MemorySettings`: 14 files, 80 tests pass.
- `apps/mobile` `vp test run src/features/library src/i18n/catalogs.test.ts`: 2 files, 8 tests pass.
- `apps/web` `tsc --noEmit`: clean. `apps/mobile` `pnpm run typecheck`: clean.
- `pnpm check:i18n`: 0 missing, 0 problems. `node scripts/check-discipline.ts origin/goat2`: 0 findings.
- `pnpm check:ratchets`: only `rust-file-lines-over-1000` 251/250, identical on the base without this change.
- Playwright (`GOAT2_WEB_PORT=5791`): the three Memory tests in `settings-list-detail.spec.ts` pass (light, dark, edit).
- Red first: a jsdom probe on 4e4150eea7 showed the frontmatter H2, literal `<!-- fact:… -->` text and the
  non-identical untouched codec round trip that the new tests assert against.

NOT RUN: GOAT Dev iPhone simulator before/after (this Mac has no iOS simulators installed); `pnpm -r typecheck`
across all packages (only apps/web and apps/mobile changed); web browser-project vitest.

## Code review round 1 (Terra xhigh, same thread): REQUEST_CHANGES -> fixed

- P1 list granularity: an edited list now pairs with the unmatched source list of the same kind between the same
  neighbours and aligns item by item; unchanged items keep their source (markers, numbers, nested lines), edited items
  keep the list's marker and numbering; `<ol start>` is carried into the editor. Test: edit one item each in a `5.`
  ordered list with nested `*` children and a `*` bullet list; output differs only in the edited lines.
- P1 create race: `onCreate` no longer replaces a map an earlier edit built. Test with fake timers (edit, create
  timer, edit, save) fails with the old assignment and passes now.
- P2 mobile reader: comments inside code spans and indented code stay; text after a multi-line comment closes is shown
  (`hostMemoryReader.test.ts`). P2 web: badge colours use tokens without hex fallbacks.
- Verification after the fixes: web memory vitest 14 files / 82 tests, mobile 3 files / 10 tests, web and mobile tsc
  clean, check:i18n clean, ratchets only the base `rust-file-lines-over-1000` +1.

## Code review round 2 (final, Terra xhigh, same thread): REQUEST_CHANGES -> fixed

- P1: list preservation stopped at top-level items, and nested ordered lists lost their `start`, so editing
  `- Parent` above `5. Fifth / 6. Sixth` saved `1. Fifth / 2. Sixth`. Fix: the source map keeps a tree of list items
  (`buildSourceList`: head line, nested lists); an edited item keeps its own marker/number, its head line when only
  nested items changed, and merges its nested lists the same way (`mergeList` / `serializeMergedItem`); nested
  `<ol start>` is parsed. Test "keeps nested lists ... when a parent or a nested item is edited" fails on the round-1
  codec and passes now. Create-race guard confirmed correct by the reviewer.
- No third review round (owner rule: at most two). Verification after the fix: web memory vitest 14 files / 83 tests,
  web tsc clean, ratchets only the base `rust-file-lines-over-1000` +1.
