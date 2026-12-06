# 60 Planned & Backend-Gated Surfaces

> **Zero-Stub Rule (`DESIGN.md` §10.1 & `docs/DECISIONS.md` 2026-11-30 / 2026-12-06):** Never park a shipped Phase 1 Desktop surface behind a `Planned` placeholder. Every visible control either works end-to-end through `goat2-host` or clearly states why a host capability is not yet wired.

One shared component (`apps/web/src/planned/Planned.tsx`) and one registry (`apps/web/src/planned/registry.ts`) track any remaining unshipped or conditionally gated UI entries so they are pruned cleanly as backend capabilities land.

States: `live` = shipped and backed by `goat2-host` · `gated` = live when host capability is active, fallback shell otherwise · `planned` = backend wire command or viewer dependency not yet wired · `retired` = intentionally removed in Phase 1 Desktop.

## Shipped Phase 1 Desktop Surfaces (No Stubs)

All 9 far-left rail workspaces, the 4-group / 10-page Settings IA, and the right-panel tabs are live in Phase 1 Desktop:

| Surface | State | Notes |
|---|---|---|
| `Bots` (`bot-chat`, `queued-inputs`, `worker-threads`, `pinned-bots`, `rail-add-bot`, `new-bot`, `decision-cards`, `bot-settings`) | `live` | Unified single-layer composer, editorial `BotInspector`, `RENDER-STABILITY-01/02` |
| `Threads` (`thread-list`, `thread-filters`, `attachments`, `voice`, `runtime-picker-*`, `multiplexer`) | `live` | `Pinned -> Priority -> Threads N ^` shelf, split panes, unified model/effort/speed picker, `NEW-CHAT-MODEL-01` |
| `Inbox` | `live` | Master-detail inline decision well (`Waiting (N)` + `All v` filter) |
| `Usage` | `live` | `Remaining / Tokens & cost` ledger with `@goat2/provider-icons` quota bars |
| `Pulls` (`pull-requests`, `panel-pull-requests`) | `gated` | Live when `host_status.forge === true`; remove fallback registry entries once forge host is always active |
| `Memory` (`library-memory`) | `live` | Unified Settings `Memory & Storage` with folder-accordion tree + open TipTap 3 Live WYSIWYG canvas |
| `Routines` | `live` | Dedicated rail workspace with `Defaults` sheet (duplicate Settings page retired) |
| `Fleet` | `live` | Unified Control Center (`Table · Devices · Routing · Analysis` + `+ Add machine or phone`); Settings `System -> Fleet & Devices ↗` jumps here |
| `Settings` (`settings-accounts`, `search`) | `live` | 4 groups · 10 pages + single `<SettingsNav>` / `V1CommandPalette` search + `720px` single-column stack + `>` drill-down |
| Right panel (`panel-terminal`, `panel-browser`, `panel-files`, `panel-diff`, `panel-device`, `panel-side-chat`) | `live` | Terminal drawer/tab via `herdr-core`, built-in browser preview, files, git diff, computer-use device view, side chat |
| Topbar `notifications` bell | `retired` | Intentionally removed in Phase 1 Desktop (`DESIGN.md` §4.1); notifications configured under `General #notifications` |

## Remaining `apps/web/src/planned/registry.ts` Entries

When a capability below finishes host wiring, delete its entry from `apps/web/src/planned/registry.ts` and remove its row here (then run `node scripts/check-ratchets.ts --lower`):

| Registry id | State | Reason / Prerequisite |
|---|---|---|
| `files-office` | `planned` | Office document preview (Word / Excel / PowerPoint viewer not yet bundled) |
| `files-archive` | `planned` | Archive & SQLite inspection (`jszip` / `sql.js` viewer not yet bundled) |
| `pull-requests`, `panel-pull-requests` | `gated` | Bypassed when `host_status.forge === true`; prune once forge host is unconditional |
| `machines-run-agents`, `machines-connect`, `machines-phone-notifications`, `machines-pairing`, `machines-add` | `planned` | Machine-settings controls awaiting host wire commands (`machines` & `routines` retired in Phase 1 Desktop) |
| `settings-section`, `activity` | `planned` | Residual registry keys scheduled for pruning once all remaining planned fallbacks are retired |

## Phase 2 Deferral

| Surface | State | Notes |
|---|---|---|
| `apps/mobile` design parity | `planned` (Phase 2) | Frozen during Phase 1 Desktop; adopts root `DESIGN.md` §10.2 tokens and 4-group/10-page Settings IA with `GOAT Dev iPhone` before/after simulator captures |
