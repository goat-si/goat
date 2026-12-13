# 60 Planned & Backend-Gated Surfaces

> **Zero-Stub Rule (`DESIGN.md` §10.1 & `docs/DECISIONS.md` 2026-11-30 / 2026-12-06):** Never park a shipped Phase 1 Desktop surface behind a `Planned` placeholder. Every visible control either works end-to-end through `goat2-host` or clearly states why a host capability is not yet wired.

The planned registry (`apps/web/src/planned/`: `registry.ts`, the `Planned` badge and `plannedProps`) was retired on 2026-12-10 when Part 3 closed: GOAT 2 draws no "not built yet" shell. A surface that is not built is absent, and a file without a viewer shows the "no preview" state with a Save button. `apps/web/src/ui-state/noPlannedShells.test.ts` fails if the folder or a planned shell comes back.

States: `live` = shipped and backed by `goat2-host` · `gated` = live when host capability is active, fallback shell otherwise · `planned` = backend wire command or viewer dependency not yet wired · `retired` = intentionally removed in Phase 1 Desktop.

## Shipped Phase 1 Desktop Surfaces (No Stubs)

All 9 far-left rail workspaces, the 4-group / 10-page Settings IA, and the right-panel tabs are live in Phase 1 Desktop:

| Surface | State | Notes |
|---|---|---|
| `Bots` (`bot-chat`, `queued-inputs`, `worker-threads`, `pinned-bots`, `rail-add-bot`, `new-bot`, `decision-cards`, `bot-settings`) | `live` | Unified single-layer composer, editorial `BotInspector`, `RENDER-STABILITY-01/02` |
| `Threads` (`thread-list`, `thread-filters`, `attachments`, `voice`, `runtime-picker-*`, `multiplexer`) | `live` | `Pinned -> Priority -> Threads N ^` shelf, split panes, unified model/effort/speed picker, `NEW-CHAT-MODEL-01` |
| `Inbox` | `live` | Master-detail inline decision well (`Waiting (N)` + `All v` filter) |
| `Usage` | `live` | `Remaining / Tokens & cost` ledger with `@goat2/provider-icons` quota bars |
| `Pulls` | `live` | Every packaged host runs the forge service (`serves_forge`). A host without it keeps Pulls off the rail (v1 `destinationRail.logic.ts`); the rail More menu still opens the Pulls screen, which says 'Forge integration is not enabled on this host.', and a kept right-panel Pull Requests tab shows the same reason |
| `Memory` (`library-memory`) | `live` | Unified Settings `Memory & Storage` with folder-accordion tree + open TipTap 3 Live WYSIWYG canvas |
| `Routines` | `live` | Dedicated rail workspace with `Defaults` sheet (duplicate Settings page retired) |
| `Fleet` | `live` | Unified Control Center (`Table · Devices · Routing · Analysis` + `+ Add machine or phone`); Settings `System -> Fleet & Devices ↗` jumps here |
| `Settings` (`settings-accounts`, `search`) | `live` | 4 groups · 10 pages + single `<SettingsNav>` / `V1CommandPalette` search + `720px` single-column stack + `>` drill-down |
| Right panel (`panel-terminal`, `panel-browser`, `panel-files`, `panel-diff`, `panel-device`, `panel-side-chat`) | `live` | Terminal drawer/tab via `herdr-core`, built-in browser preview, files, git diff, computer-use device view, side chat |
| Topbar `notifications` bell | `retired` | Intentionally removed in Phase 1 Desktop (`DESIGN.md` §4.1); notifications configured under `General #notifications` |

## Not Built Yet (No Shell)

These were the last three registry entries. None of them has a placeholder in the UI now (retired 2026-12-10, [devlog](../design/devlog/2026-12-10-retire-planned-registry.md)).

| Former id | What a person sees now | Reason / Prerequisite |
|---|---|---|
| `activity` | No Activity item on the rail or in the rail More menu; a saved rail order that names it is ignored | Cross-bot activity feed not built (no host feed); Part 10 (Autonomous Bots) adds the destination with the feed. GOAT 1 has no such destination; the sidebar Activity view is a different surface (a recency-ordered thread list) |
| `files-office` | `OfficeFilePreview.tsx` (via `AttachmentFilePreview.tsx`) renders `.docx`, `.xlsx`, and `.pptx` inline via the lazy worker-based viewer in `apps/web/src/office/` (including encrypted Open XML password unlock); non-Open-XML formats (`.odt`, `.ods`, `.odp`, `.rtf`, `.epub`, `.ipynb`) keep `NoFilePreview.tsx` with the subheader Save button | Open XML 3-Office viewer (`.docx`, `.xlsx`, `.pptx`) shipped using offline `@betteroffice/*` workers; ODF/RTF/EPUB/Notebook viewers remain post-GA |
| `files-archive` | `BinaryFilePreview.tsx` renders safe read-only ZIP archive inspection (`ArchiveFilePreview.tsx`, with zip-slip, symlink, collision, and zip-bomb guards); non-ZIP archives (`.tar`, `.gz`, `.7z`, etc.) and SQLite databases keep the "no preview" state | ZIP read-only inspection shipped (Part 3); non-ZIP archive extractors and `sql.js` SQLite viewer remain post-GA |

Earlier retired ids: `machines`, `routines`, `settings-section`, `thread-details`, `panel-files`, `panel-diff`, `settings-accounts`, `runtime-picker-other`, `terminal-lens`, `thread-filters`, and (2026-12-09) `machines-run-agents`, `machines-connect`, `machines-phone-notifications`, `machines-pairing`, `machines-add`, `pull-requests`, `panel-pull-requests`. Settings › Machines now draws only what the host serves: the "Connections on this network" switch (`host_status.lanConnections`), Devices (`host_status.phones`; System › Devices says when it is unavailable) and Add a machine (`host_status.sshConnect`).

## Phase 2 Deferral

| Surface | State | Notes |
|---|---|---|
| `apps/mobile` design parity | `planned` (Phase 2) | Frozen during Phase 1 Desktop; adopts root `DESIGN.md` §10.2 tokens and 4-group/10-page Settings IA with `GOAT Dev iPhone` before/after simulator captures |
