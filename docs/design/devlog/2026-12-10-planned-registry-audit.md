# 2026-12-10 Planned registry and stub placeholder audit

Base `73fb03a564` (origin/goat2). Scope: every entry in `apps/web/src/planned/registry.ts`, every consumer of the
planned modules in `apps/web`, and the `unwired-stub-placeholders` ratchet (`scripts/ratchets.json`,
`scripts/lib/ratchet-source.ts`). Goal: wire any entry whose capability already exists on `goat2` and remove its stub;
keep the rest honest; lower the ceiling only to a new measured count.

## Outcome

Nothing could be wired. Each remaining entry still lacks the capability it describes, so all three stay, and the
ratchet stays at 38 / 38. This change updates docs only.

## Registry entries

| Entry | Where it renders | What exists on `goat2` | Decision |
|---|---|---|---|
| `activity` | `apps/web/src/app/rail.tsx` rail item (`plannedProps`), off the default rail (`v1/seam/goat2/sidebar/railPrefs.ts`) | No host feed of bot activity. GOAT 1 (`916b5ccc1b2`) has no rail Activity destination; its `ActivityIcon` is Fleet's icon (v1 `components/sidebar/DestinationRail.tsx`). The sidebar Activity view (`useSidebarActivityToggle`) is a recency-ordered thread list with its own toggle and shortcut. | Keep. Pointing the rail button at the sidebar toggle would change what it means and duplicate a live control. |
| `files-office` | `v1/seam/components/files/OfficeFilePreview.tsx` | v1 `OfficeViewer` is about 40 files (`components/files/office/**`, `officePreview.worker.ts`) and needs `@betteroffice/docx`, `xlsx`, `pptx`, `fonts` and `fonts-cjk`; none are installed. | Keep. Needs a viewer lift with new dependencies. |
| `files-archive` | `v1/seam/components/files/BinaryFilePreview.tsx` | `jszip` and the bounded ZIP reader (`packages/v1/client-runtime/src/zip/boundedZip.ts`) are lifted. v1 `BinaryViewer.tsx` (402 lines), `binaryPreview.worker.ts` (259), its protocol and reader are not, and the worker needs `sql.js` for SQLite, which is not installed. | Keep. Needs a viewer and worker lift plus a WASM dependency. |

The planned modules also hold `hiddenProps` (`apps/web/src/planned/Planned.tsx`), which hides two controls: the topbar
`share` (`app/Workspace.tsx`) and the New Bot `bot-photo` upload (`bot-home/NewBot.tsx`). `app.css` hides both
(`[data-goat2-hidden-control]`).

- `bot-photo`: no host command sets a bot photo. Stays hidden.
- `share`: the host has guest share primitives (`crates/goat2-host-core/src/gateway/mod.rs`): `POST
  /api/gateway/shares` mints a signed, read-only, time-bounded token for one thread behind the UI bearer token, a revoke
  route, and `GET /s/{token}` returns the redacted messages as JSON. That is not yet a feature a person can use: the host
  listener binds 127.0.0.1 (`crates/goat2-host/src/server.rs` calls `bind_exclusive`,
  `crates/goat2-host-kit/src/net.rs`; its wildcard sockets are port guards only), and GOAT 2 has no built-in guest URL
  reachable from another device: Pen delivery is authenticated peer traffic, not a public route. `/s/{token}` serves
  JSON with no guest page, and no client code calls the gateway; the lifted v1 share seams say the same
  (`apps/web/src/v1/seam/components/chat/guestShareAvailability.ts`, `guestShareDialogState.ts`). GOAT 1's Share with
  guest (`components/chat/GuestShareControls.tsx`, `guestShareAvailability.ts`) was a beta behind Settings > Beta >
  Guest links that handed out a public URL to a rendered guest view. Showing the button now would hand out links a
  guest cannot open without a tunnel the person sets up themselves, so it stays hidden until a reachable guest URL, a
  guest page and the beta switch exist.

## Ratchet findings

`pnpm check:ratchets` measures `unwired-stub-placeholders 38 / 38`. The findings are the set reviewed in
[2026-12-09-unwired-stub-placeholders](./2026-12-09-unwired-stub-placeholders.md) and
[2026-12-10-unshipped-refusals](./2026-12-10-unshipped-refusals.md): `Unshipped` refusals of MCP options that have not
shipped, the `Feed` refusal for `watch_*` feeds a `WsHost` does not serve, the older-host diff scope texts, the mobile
daily-usage note, and one web refusal. None is in the planned registry.

The web refusal is `remoteProjectSettingsDetail` (`apps/web/src/host/remoteAction.ts`), shown for Project settings on a
remote thread. It stays honest because `/settings/projects` is still in `SETTINGS_DEVICE_ONLY_PATHS`
(`apps/web/src/settings/settingsScope.tsx`) and no host forwards remote project settings.

## What removing the rest needs

- `activity`: a host feed of what each bot did, then a rail screen for it.
- `share`: a guest URL reachable from outside this machine, a rendered guest page for `/s/{token}`, the Guest links
  beta switch, and the v1 share dialog (create, copy, revoke) on the client.
- `files-office`: lift v1 `OfficeViewer` and its workers with the `@betteroffice/*` packages (bundle size and fonts to
  review).
- `files-archive`: lift v1 `BinaryViewer` and `binaryPreview.worker.ts`; archives can use the bounded ZIP reader already
  lifted, SQLite needs `sql.js` and its WASM asset under the app CSP.
- Ratchet: the product decisions listed in the 2026-12-09 entry (wire or drop each unshipped MCP option), and remote
  Settings > Projects over Pen 2.

## Gates

- A-Gate (Codex gpt-6.1-terra xhigh): FAIL with one P2, folded: the first draft said no host can share a thread, but
  the gateway mints and serves guest share tokens. Reassessed above: the primitives exist, the user path does not, so
  `share` stays hidden. The reviewer corroborated the three registry entries, the viewer gaps and the 38 / 38 count.
- C-Gate (Codex gpt-6.1-terra xhigh) on `7366172141`: FAIL on documentation only, no P0/P1, all folded. P2: this entry
  still said pending for the C-Gate and verification. P3: the listener citation named a test helper (now
  `bind_exclusive`); `hiddenProps` lives in `Planned.tsx`, not `registry.ts`; "only this machine can open" ignored a
  tunnel a person sets up themselves (now qualified). The reviewer confirmed the three entries stay, the viewers are
  missing, Share should stay hidden (no public guest path through Pen), and `unwired-stub-placeholders 38 / 38`.

## Verification

Run on this branch (docs-only diff on base `73fb03a564`):

- `pnpm -r typecheck`: exit 0.
- `pnpm check:i18n`: 9 languages, 0 missing keys, 0 problems.
- `pnpm check:ratchets`: exit 0, `unwired-stub-placeholders 38 / 38`, no ratchet failing; ceiling unchanged.
- `python3 scripts/v1-lift.py --check`: 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `@goat2/web` Vitest `src/planned`, `MachinesSettingsPage.test.tsx`, `NewBot.test.tsx`: 4 files, 40 tests passed.

NOT RUN: Playwright Light/Dark screenshots (no UI changed; PR carries `ui-screenshot-waived`), cargo checks and
tests (no Rust changed), live LAN, Pen or tunnel reachability tests of `/s/{token}`, full CI suite.
