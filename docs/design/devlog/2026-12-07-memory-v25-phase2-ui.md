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

