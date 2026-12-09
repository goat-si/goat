# @goat2/web — GOAT 2 Desktop & Web UI

The GOAT 2 React renderer wired to `goat2-host` over the WebSocket API using generated types from `packages/contracts-rs` (`docs/structure/30_wire.md`).

All visual design, tokens, layout geometry, Settings IA, Memory editor, motion, and rendering stability contracts are governed by root [`DESIGN.md`](../../DESIGN.md) and [`.agents/skills/goat2/references/design-system.md`](../../.agents/skills/goat2/references/design-system.md). Read them before modifying any UI surface.

## Run

| Command | What it does |
|---|---|
| `pnpm --filter @goat2/web dev` | Prototype mode (`VITE_GOAT2_MODE=prototype`): in-page demo host with "Demo" tag in the top bar |
| `pnpm --filter @goat2/web dev:host` | Live host mode: `?host=ws://127.0.0.1:<port>/ws&token=<t>` connects to a real `goat2-host`; shows "Not connected" without one |
| `pnpm --filter @goat2/web build` | Desktop production bundle (loaded by Electron preload with `window.goat2Host = {wsUrl, token, build}`) |
| `pnpm --filter @goat2/web build:prototype` | Static prototype bundle (`VITE_GOAT2_MODE=prototype`, relative base `./`) |
| `pnpm --filter @goat2/web test` | Vitest suite: host store, outbox, UI seams, and component tests |
| `pnpm --filter @goat2/web shots` | Playwright visual captures and click-through verification |
| `pnpm --filter @goat2/web e2e:ui [spec]` | Playwright UI mode served on `127.0.0.1` (free port, printed): open it in any browser, GOAT's tab included, to watch a spec run |

## Host selection (`src/host/HostProvider.tsx`)

`?fake=<scene>` -> deterministic fake host (verification only); `window.goat2Host` or `?host=` -> real `goat2-host`; prototype build flag -> demo fake host; anything else -> honest disconnected state (cached cards, queued outbox, zero fake data).

## Checking the demo host in GOAT's browser

GOAT's built-in tab (`screen.tab()` in `goat_screen_run`) navigates and clicks; it does not call the `window.__goat2FakeHost` hooks the specs use. Two things cover what it cannot do:

- **Demo presets.** `?fake=<scene>&demo=<preset>[,<preset>]` puts the fake host into a hook state on load (`src/host/demoPresets.ts`), for example `/?fake=1&demo=lan-off,phone-scan`. Presets: `phones` (Devices section), `phone-scan` (Devices, and a demo phone scans each new QR after 1.5 s), `lan` / `lan-off` (the "Connections on this network" switch, on / off), `lan-relayless` (the switch on a host without a relay), `fleet` (several machines), `fleet-rows` (Full Mac / Quiet Mac), `identity-alerts`. One preset per group (phones, lan, fleet); an unknown name, a clash, a fleet preset on a scene with its own fleet, or presets on the prototype demo without `?fake=` show the error screen (the reason is under Error details) instead of the default demo. Without `?fake=` outside the prototype build there is no fake host, so `demo=` does nothing.
- **Watching a spec.** `pnpm --filter @goat2/web e2e:ui e2e/<name>.spec.ts` serves Playwright UI mode on loopback and prints its address; open it in a GOAT tab to run the spec and watch each step with the spec's own viewport and `emulateMedia` theme. The dev server it starts uses `GOAT2_WEB_PORT` (default 5733, refused when busy), separate from the UI's own port, and Vite refuses to start while another `vite` dev server of the same worktree runs: stop that one first. The gate stays the CLI run: `pnpm --filter @goat2/web shots e2e/<name>.spec.ts` with its exit code.

For an ad hoc look at light or dark, switch Settings > Appearance in the tab. Viewport size and reduced motion have no tab control; check those through a spec.

## Design System & Architecture

- **Tokens & Chrome (`DESIGN.md`):** Pure carbon Light (`#F5F5F5 -> #FAFAFA -> #FFFFFF`) and OLED deep black Dark (`#0B0B0C -> #070708 -> #020203`), dual `14px` left-arc panes (`border-top` + `border-left` only), `96px` 3-pane bottom merge fade with `z-index: 30` crisp bottom controls, `40px` lineless topbar, `236px` (`168px` min) Threads sidebar, unified single-layer `14px` composer, 4-group / 10-page `720px` single-column Settings + `>` drill-down, and TipTap 3 Live WYSIWYG Memory.
- **Historical layout primitives (`src/paper/parts.tsx`):** Legacy generated layout primitives kept only where still imported; new and updated UI follows root `DESIGN.md` tokens and shared primitives rather than regenerating Paper boards.
- **Backend-gated placeholders (`src/planned/`):** Strictly limited to unshipped backend-gated entries listed in [`docs/structure/60_planned.md`](../../docs/structure/60_planned.md). Shipped Phase 1 Desktop surfaces must have zero `Planned` stubs; keep `pnpm check:ratchets` and `pnpm check:i18n` green.
