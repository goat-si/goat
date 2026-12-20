# Desktop subframe navigation guard fix for live-html, html.render, and HTML Artifact Preview (#6835)

## Goal
Restore `live-html` blocks (`/live-visual-shell.html`), `html.render` widgets (`http://127.0.0.1:<port>/api/assets/...`), HTML Artifact Preview (`http://127.0.0.1:<port>/api/artifacts/render/...` and hosted `/artifact-shell.html`), thread-popout document viewer fallback (`/doc-viewer-shell.html`), and inline `about:srcdoc` sandboxes across Desktop main windows and thread popouts (macOS, Windows, Linux) without weakening `#6463`'s top-level, redirect, window-open, or external subframe security invariants.

## 4-Layer Vertical Wiring Table (C4 — Security / Electron Navigation Guard)
| Layer | File(s) | Responsibility |
|---|---|---|
| Core Policy | [rendererNavigation.ts](../../../apps/desktop/src/window/rendererNavigation.ts), [subframeNavigationPolicy.ts](../../../apps/desktop/src/window/subframeNavigationPolicy.ts), [ElectronProtocol.ts](../../../apps/desktop/src/electron/ElectronProtocol.ts) | Keep `isSameOriginRendererNavigation` (`isAppUrl`) strictly blocking `/live-visual-shell.html`, `/doc-viewer-shell.html`, `/artifact-shell.html` (incl. encoded-slash/backslash/dot-segment/subpath variants) and all host HTTP routes for top-level navigation; allow only exact canonical same-origin sandbox shells, active loopback host `/api/assets/...` & `/api/artifacts/render/...` routes, and exact `about:srcdoc` in subframes; emit `Permissions-Policy` and `Referrer-Policy: no-referrer` on all sandbox shells and reject decoded backslashes in `serveDesktopAsset`. |
| Window & IPC Contract | [attachMainWindow.ts](../../../apps/desktop/src/window/attachMainWindow.ts), [threadPopouts.ts](../../../apps/desktop/src/window/threadPopouts.ts), [mainIpcHandlers.ts](../../../apps/desktop/src/mainIpcHandlers.ts), [mainSubsystems.ts](../../../apps/desktop/src/mainSubsystems.ts) | Export `attachMainWindowNavigation` and `isAllowedDesktopSubframeUrl` from `mainSubsystems.ts` (keeping the boot chunk under the 200,000-byte budget at 195.0 KiB) and wire `isAllowedSubframeUrl` into both main-window and popout `will-frame-navigate` guards while keeping `will-navigate`, `will-redirect`, and `setWindowOpenHandler` strictly on `isAppUrl`. |
| Main Composition | [main.ts](../../../apps/desktop/src/main.ts) | Define single-source-of-truth `isAllowedSubframeUrl` gated on `subsystemsInstalled` and live `hostEndpointOf(supervisor.state).wsUrl`, wired into both `lazy.attachMainWindowNavigation` and `createMainIpcHandlers`. |
| Tests & Proof | [rendererNavigation.test.ts](../../../apps/desktop/src/window/rendererNavigation.test.ts), [attachMainWindow.test.ts](../../../apps/desktop/src/window/attachMainWindow.test.ts), [threadPopouts.test.ts](../../../apps/desktop/src/window/threadPopouts.test.ts), [ElectronProtocol.test.ts](../../../apps/desktop/src/electron/ElectronProtocol.test.ts) | Fail-first red→green tests covering main & popout windows, packaged (`goat2://`, `goat2-nightly://`, `goat2-dev://`) & dev (`http://localhost:5733/`) origins, HTML Artifact Preview, `html.render`, `live-html`, `doc-viewer-shell.html`, `about:srcdoc`, and adversarial bypass negatives. |

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d` (2026-12-20).
- Root cause: `#6463` (`b52e8536f`) attached `createSubframeNavigationGuard({ isAppUrl, log })` to `will-frame-navigate` on both main windows and thread popouts. Because `isAppUrl` (`isSameOriginRendererNavigation`) intentionally excludes untrusted sandbox shells (`/live-visual-shell.html`, `/doc-viewer-shell.html`) and rejects non-app-origin loopback host URLs (`http://127.0.0.1:<port>/api/assets/...`, `/api/artifacts/render/...`), Electron cancelled legitimate subframe loads:
  - Windows Desktop live repro (Issue #6835): `live-html` blocks and `html.render` widgets never rendered; `desktop.log` recorded repeated `stopped subframe navigation`.
  - macOS Desktop live repro (`0.1.0-nightly.20261220.1`): HTML Artifact Preview (`ArtifactFrame` loading `http://127.0.0.1:<port>/api/artifacts/render/<token>/index.html`) stayed on `data-shown="false"` (solid black empty frame).

## Decisions
- Keep `isSameOriginRendererNavigation` (`isAppUrl`) strict for top-level navigation, IPC trust (`trustedInvoke`), `window.open`, and `will-redirect` (blocking open-redirect chains into sandbox shells or host HTTP routes), and expand `UNTRUSTED_SANDBOX_SHELL_PATHS` to include `/artifact-shell.html` plus shell subpaths (`/<shell>/...`) with backslash and POSIX `.` / `..` normalization.
- Allow subframes (`will-frame-navigate` with `isMainFrame === false`) only for:
  1. Exact canonical same-origin `/live-visual-shell.html`, `/doc-viewer-shell.html`, `/artifact-shell.html` (rejecting uppercase, percent-encoding, `//`, trailing `/`, subpaths, dot segments, backslashes, whitespace, and credentials so both Vite dev middleware and `ElectronProtocol` zero-egress CSP always apply).
  2. Active loopback host HTTP(S) origin (`127.0.0.1`, `localhost`, `[::1]` derived live from `hostEndpointOf(supervisor.state).wsUrl`, failing closed when absent) restricted to traversal-free `/api/assets/<segments>` and `/api/artifacts/render/<segments>` routes.
  3. Exact `about:srcdoc` (for parent-owned `FontViewer` / `McpAppFrame` / fallback `srcdoc` sandboxes).
- Place `subframeNavigationPolicy.ts` (and `attachMainWindowNavigation`) behind `mainSubsystems.ts` (which always installs before any window exists, pinned by `startupImportGraph.test.ts`), keeping the desktop boot chunk at 195.0 KiB (`<= 200,000` bytes).

## Active Branch & Commits
| Branch | Scope | Pre-devlog Tip SHA (date) |
|---|---|---|
| `fix/desktop-live-visual-subframe-guard-6835` | `apps/desktop/src/{main,mainIpcHandlers,mainSubsystems}.ts`, `apps/desktop/src/window/{rendererNavigation,subframeNavigationPolicy,attachMainWindow,threadPopouts}*.ts`, `apps/desktop/src/electron/ElectronProtocol*.ts` | `60735cc5dd44309d44c58eb026d27878b5ab88b5` (2026-12-20; builds on `2bb40ae886`) |

## Verification Proofs
- Fail-first red→green verified before fix: `attachMainWindow.test.ts:264` failed with `subShellPrevented === true` on `goat2://app/live-visual-shell.html` before the patch; all 79 targeted tests pass after the fix.
- Fresh verification on `60735cc5dd44309d44c58eb026d27878b5ab88b5`:
  - `TMPDIR=/tmp pnpm --filter @goat2/desktop typecheck` → exit 0.
  - `TMPDIR=/tmp pnpm --filter @goat2/desktop build` → exit 0 (`boot: main.js, rolldown-runtime-DJQ7bB_9.js 195.0 KiB, 76 modules; 17 lazy chunks`).
  - Targeted desktop suites (`bootBundle`, `startupImportGraph`, `mainPostPaint`, `deepLinks`, `guestContextMenu`, `attachMainWindow`, `rendererNavigation`, `threadPopouts`, `threadPopoutWindow`, `ElectronProtocol`) → **79/79 passed, 0 failed**.
  - `TMPDIR=/tmp pnpm check:ratchets` → exit 0 (`13581 source files scanned`; `rust-file-lines-over-1000: 134/134`, `file-lines-over-1000: 0/0`, `non-null-assertions: 0/0`, `casts-to-any: 0/0`).
  - `TMPDIR=/tmp pnpm audit:unwired-seams` → exit 0 (`phone-command-wiring 0/0`, `builtin-skill-core-wiring 0/0`, `device-action-and-frame-parity 0/0`, `ts-orphan-exports-and-stubs 216/219`).
  - `TMPDIR=/tmp pnpm check:regex-linear` → exit 0 (`660 files, 948 regexes checked`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` → `discipline: 0 finding(s)`.
- Independent Neon C-Gate security & regression review (`invoke_subagent` `Desktop Security Auditor`):
  - Round 1 on `2bb40ae88`: `CHANGES_REQUESTED` (0 P0, 1 P1 encoded-slash/backslash dot-segment bypass in `normalizePathname`, 1 P2 `Permissions-Policy`/`Referrer-Policy` headers on `/live-visual-shell.html` & `/artifact-shell.html`, 1 P3 whitespace/1-arg/JSDoc hygiene).
  - Round 2 on `60735cc5d`: **APPROVED** (`P0: 0, P1: 0, P2: 0, P3: 0`).
- Full `pnpm --filter @goat2/desktop test` ran on this Linux host (Node `v22.24.0`, repo engine `26.12.1`): 2062 passed; 5 pre-existing unrelated baseline failures reproduced identically on `origin/goat2` (`compileCache.test.ts`, `stopComputerUse.test.ts`, `updaterAsarFs.test.ts`, `BrowserSession.test.ts` on Node 22) plus `bootBundle.test.ts` which was fixed and now passes 9/9.
- `NOT RUN:` Rust `cargo fmt` / `cargo clippy` / `cargo test` (zero Rust files modified), live macOS/Windows GUI Electron interactive click-through (Linux headless host; covered by Electron `will-frame-navigate` / `will-navigate` / `will-redirect` / `setWindowOpenHandler` / `ElectronProtocol` automated regression tests).
