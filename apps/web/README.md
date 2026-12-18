# @goat2/web — GOAT 2 Desktop & Web UI

The GOAT 2 React renderer wired to `goat2-host` over the WebSocket API using generated types from `packages/contracts-rs` (`docs/structure/30_wire.md`).

All visual design, tokens, layout geometry, Settings IA, Memory editor, motion, and rendering stability contracts are governed by root [`DESIGN.md`](../../DESIGN.md) and [`.agents/skills/goat2/references/design-system.md`](../../.agents/skills/goat2/references/design-system.md). Read them before modifying any UI surface.

## Run

| Command | What it does |
|---|---|
| `pnpm --filter @goat2/web dev` | Prototype mode (`VITE_GOAT2_MODE=prototype`, set by `scripts/vite-prototype.mjs` on every OS unless the environment already sets it): in-page demo host with "Demo" tag in the top bar |
| `pnpm --filter @goat2/web dev:host` | Live host mode: `?host=ws://127.0.0.1:<port>/ws&token=<t>` connects to a real `goat2-host`; shows "Not connected" without one |
| `pnpm --filter @goat2/web build` | Desktop production bundle (loaded by Electron preload with `window.goat2Host = {wsUrl, token, build}`) |
| `pnpm --filter @goat2/web build:prototype` | Static prototype bundle (`VITE_GOAT2_MODE=prototype` through `scripts/vite-prototype.mjs`, relative base `./`) |
| `pnpm --filter @goat2/web test` | Vitest suite: host store, outbox, UI seams, and component tests |
| `pnpm --filter @goat2/web shots` | Playwright visual captures and click-through verification |
| `pnpm --filter @goat2/web e2e:ui [spec]` | Playwright UI mode served on `127.0.0.1` (free port, printed): open it in any browser, GOAT's tab included, to watch a spec run |
| `pnpm --filter @goat2/web e2e:matrix` | The GOAT browser E2E matrix (`e2e/goat-browser-matrix.spec.ts`): demo scenes x light/dark x desktop 1280x800 / mobile 390x844 |

## Host selection (`src/host/HostProvider.tsx`)

`?fake=<scene>` -> deterministic fake host (verification only); `window.goat2Host` or `?host=` -> real `goat2-host`; prototype build flag -> demo fake host; anything else -> honest disconnected state (cached cards, queued outbox, zero fake data).

## Checking the demo host in GOAT's browser

GOAT's built-in tab (`screen.tab()` in `goat_screen_run`) navigates and clicks; it does not call the `window.__goat2FakeHost` hooks the specs use. Two things cover what it cannot do:

- **Demo presets.** `?fake=<scene>&demo=<preset>[,<preset>]` puts the fake host into a hook state on load (`src/host/demoPresets.ts`), for example `/?fake=1&demo=lan-off,phone-scan`. Presets: `phones` (Devices section), `phone-scan` (Devices, and a demo phone scans each new QR after 1.5 s), `lan` / `lan-off` (the "Connections on this network" switch, on / off), `lan-relayless` (the switch on a host without a relay), `fleet` (several machines), `fleet-rows` (Full Mac / Quiet Mac), `identity-alerts`, `models` (a model catalog with every composer control: Claude Opus with effort, Ultracode, Fast and a 200K / 1M context, Haiku with no options, Codex with Cyber Access and Persistence mode, Cursor's Composer 2 with a thinking switch). One preset per group (phones, lan, fleet, models); an unknown name, a clash, a fleet preset on a scene with its own fleet, or presets on the prototype demo without `?fake=` show the error screen (the reason is under Error details) instead of the default demo. Without `?fake=` outside the prototype build there is no fake host, so `demo=` does nothing.
- **Browser E2E matrix.** `node scripts/goat-browser-e2e.ts` runs every demo scene (`apps/web/e2e/matrix/matrix.ts`: `demo-home`, `demo-fleet-rows`, `demo-phones`, `demo-lan`) in light and dark at 1280x800 and 390x844 and fails a cell on a console error, a failed request (4xx/5xx or network error), the root error boundary, a missing expected text or a page painted in the wrong theme. It writes `verdict.json` (schema `goat-browser-e2e/1`, URLs without query values) and one screenshot per cell into `~/.cache/goat2/scratch/goat-browser-e2e/latest` (emptied each run; `--out` picks another folder), ready for `scripts/pr-evidence-upload.sh`. `--scene <id>` narrows it, `--list` lists scenes. `--base-url <url>` runs the `live-home` scene against a live isolated scratch host instead (no Vite server starts; never point it at a live `~/.goat2` host). `--goat-cell --base-url <url>` prints the same matrix as one `goat_screen_run` cell for GOAT's own browser (`tab.emulate`, `tab.network`, `tab.analyze`, a screenshot per cell; emulation ends with the cell).
- **Watching a spec.** `pnpm --filter @goat2/web e2e:ui e2e/<name>.spec.ts` serves Playwright UI mode on loopback and prints its address; open it in a GOAT tab to run the spec and watch each step with the spec's own viewport and `emulateMedia` theme. The dev server it starts uses `GOAT2_WEB_PORT` (default 5733, refused when busy), separate from the UI's own port, and Vite refuses to start while another `vite` dev server of the same worktree runs: stop that one first. The gate stays the CLI run: `pnpm --filter @goat2/web shots e2e/<name>.spec.ts` with its exit code.

For an ad hoc look at light or dark, switch Settings > Appearance in the tab. Viewport size and reduced motion have no tab control; check those through a spec.

## Design System & Architecture

- **Tokens & Chrome (`DESIGN.md`):** Pure carbon Light (`#F5F5F5 -> #FAFAFA -> #FFFFFF`) and soft slate-charcoal Dark (`#090C11 -> #090D13 -> #0D1117`), dual `14px` left-arc panes (`border-top` + `border-left` only), `96px` 3-pane bottom merge fade with `z-index: 30` crisp bottom controls, `40px` lineless topbar, `236px` (`168px` min) Threads sidebar, unified single-layer `14px` composer, 4-group / 10-page `720px` single-column Settings + `>` drill-down, and TipTap 3 Live WYSIWYG Memory.
- **Historical layout primitives (`src/paper/parts.tsx`):** Legacy generated layout primitives kept only where still imported; new and updated UI follows root `DESIGN.md` tokens and shared primitives rather than regenerating Paper boards.
- **Backend-gated placeholders (`src/planned/`):** Strictly limited to unshipped backend-gated entries listed in [`docs/structure/60_planned.md`](../../docs/structure/60_planned.md). Shipped Phase 1 Desktop surfaces must have zero `Planned` stubs; keep `pnpm check:ratchets` and `pnpm check:i18n` green.
