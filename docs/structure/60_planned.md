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

These 10 entries are the whole registry, and each one is rendered at runtime (audited 2026-12-08). When a capability below finishes host wiring, delete its entry from `apps/web/src/planned/registry.ts`, its `planned.<id>` key in every `apps/web/src/i18n/translations/<locale>/planned.json`, and its row here (then run `node scripts/check-ratchets.ts --lower`). `apps/web/src/planned/registry.test.ts` fails when an id no longer appears as a quoted string in any non-test file that imports the planned modules; it is a coarse orphan check and does not prove the shell is reachable.

| Registry id | State | Where it renders | Reason / Prerequisite |
|---|---|---|---|
| `activity` | `planned` | `App.tsx` rail item; off the default rail, shown only when a person turns it on from the rail More menu | Cross-bot activity feed not built |
| `pull-requests` | `gated` | `App.tsx` Pulls rail item while `host_status.forge` is false or not yet known | Forge is advertised only when the host has a forge service (`serves_forge`); prune once forge is unconditional |
| `panel-pull-requests` | `gated` | `V1ThreadRightPanel.tsx` pull request tabs while forge is off | Same as `pull-requests` |
| `files-office` | `planned` | `OfficeFilePreview.tsx` via `AttachmentFilePreview.tsx` | Word / Excel / PowerPoint viewer not yet bundled |
| `files-archive` | `planned` | `BinaryFilePreview.tsx` via `AttachmentFilePreview.tsx` | `jszip` / `sql.js` viewer not yet bundled |
| `machines-run-agents`, `machines-connect`, `machines-phone-notifications` | `planned` | Settings › Machines "On this machine" toggles (`settings/machines/MachineControls.tsx`) | Host wire commands not yet built |
| `machines-pairing` | `gated` | Settings › Machines Devices fallback (`MachinesSettingsPage.tsx`), shown by `settings/DevicesSection.tsx` while the host serves no phones (`host_status.phones` absent) | Live pairing and revoke controls replace it when the host reports phone capacity; prune once every host serves phones |
| `machines-add` | `planned` | Settings › Machines "Add machine" button when the host cannot add machines | Live when the add-machine flow is available |

Retired ids with no registry entry or translation key: `machines`, `routines`, `settings-section`, `thread-details`, `panel-files`, `panel-diff`, `settings-accounts`, `runtime-picker-other`, `terminal-lens`, `thread-filters`.

## Phase 2 Deferral

| Surface | State | Notes |
|---|---|---|
| `apps/mobile` design parity | `planned` (Phase 2) | Frozen during Phase 1 Desktop; adopts root `DESIGN.md` §10.2 tokens and 4-group/10-page Settings IA with `GOAT Dev iPhone` before/after simulator captures |
