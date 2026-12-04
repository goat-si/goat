# Lane goat2_p0_client_integrity

GOAT 1 catchup rows checked on GOAT 2 (TS only: `apps/web` without bot files, `apps/mobile`, `packages/v1/client-runtime`).
Class C2, light check. Each row is proven on GOAT 2 with a failing test first, or recorded N/A with file:line evidence.
Rows are listed in the order the lane works them (rows outside the bot coordinator's paths first).

| Row | Source | Verdict | Evidence |
|---|---|---|---|
| R1 | `docs/prd/catchup/P0.md:42` P0-03.1, GOAT 1 #3302 | FIXED (landing) | see R1 |
| R2 | `docs/prd/catchup/P0.md:29` P0-02.1, GOAT 1 #3585 | N/A | see R2 |
| R3 | `docs/prd/catchup/P0.md:30` P0-02.2, GOAT 1 #3633 | OPEN (tracing) | |
| R4 | `docs/backlog/P1.md:116` composer banners: goal, interrupt, start hold | OPEN (tracing) | |
| R5 | `docs/prd/catchup/P1.md:61` P1-04.3 desktop updater UX | DEFERRED until `goat2_update_auto` lands on origin/goat2 | |
| R6 | `docs/prd/catchup/P1.md:62` P1-04.4 item 4 | OPEN | |

## R1 · chat markdown `data-alert="constructor"` crash (P0-03.1)

Defect present on GOAT 2 at `18f046018`. The chat sanitizer kept any `dataAlert` value
(`apps/web/src/v1/packages/shared/src/markdownPipeline.ts:245`, the byte-identical v1 lift), and
`ChatMarkdown.tsx:834-835` looked the value up in a plain object
(`apps/web/src/v1/components/chat/markdownAlertPresentations.ts:10`). Raw HTML
`<blockquote data-alert="constructor">` resolved to `Object`, and React threw "Element type is invalid … Check the render
method of `MarkdownBlockquote`". A second path skips the sanitizer: `parseRawHtml={false}` with `extraRemarkPlugins`
(user messages, `TimelineUserMessageRow.tsx:982-983`).

Fix, two layers:

- The seam sanitizer (`apps/web/src/v1/seam/packages/shared/src/markdownPipeline.ts`, fourth delta) keeps `dataAlert`
  only for the six kinds ChatMarkdown presents: note, tip, important, warning, caution, insight.
- `markdownAlertPresentations.ts` exports a null-prototype table, so a lookup by any other key finds nothing. Recorded
  as `adapted:` in `scripts/v1-lift.d/markdown.txt` and in `docs/PROVENANCE.md`.

Test `apps/web/src/v1/seam/components/chat/ChatMarkdownAlerts.test.tsx`: red before the fix (5 of 7 failing on the
sanitized path with the crash above, then 3 more on the unsanitized path), 11/11 green after.

## R2 · mobile DB migration and orphaned empty DB (P0-02.1)

N/A on GOAT 2. GOAT 1 #3585 describes iOS installs that ran the pre-#3582 build, whose un-awaited move left an empty
`goat-client.db` over the kept `t3code-client.db`; recovery was for those existing installs.

- GOAT 2 never ran that build. Its migration is the post-#3582 code, byte-identical to GOAT 1 `916b5ccc1b2`
  (`apps/mobile/src/persistence/mobile-database-migration.ts:51` awaits `temporary.move(target)` and `:53` drops the
  publishing record before `:56` opens `goat-client.db`). The ordering is pinned by
  `apps/mobile/src/persistence/mobile-database-migration.test.ts:139-163` (`move`, `delete publishing`, then
  `open:goat-client.db`); 14/14 green on 2026-12-04.
- GOAT 2 mobile cannot inherit a GOAT 1 SQLite folder: it ships as `si.goat.goat2.mobile` (`.dev`, `.preview`)
  (`packages/v1/shared/src/mobileAppIdentity.ts:24-39`, used by `apps/mobile/app.config.ts:12`), while GOAT 1 ships as
  `si.goat.mobile` (`packages/shared/src/mobileAppIdentity.ts:24-39` @ `916b5ccc1b2`). Different bundle ids and
  Android packages get separate app containers, so no GOAT 2 install holds a GOAT 1 `t3code-client.db` with an empty
  `goat-client.db` beside it.
