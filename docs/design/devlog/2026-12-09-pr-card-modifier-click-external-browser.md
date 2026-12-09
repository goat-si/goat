# PR cards: Cmd/Ctrl+click opens the PR in the system browser

Date: 2026-12-09. Class: C2 (web/desktop UX). Base: `goat2` @ `95d7eba3ee`.

## Problem

Every PR card or row opens the built-in GOAT PR view on click. The owner wants the platform's "open in new
window" gesture to open the PR on its forge in the OS default browser instead: Cmd+click on macOS, Ctrl+click on
Windows and Linux, and middle-click everywhere. A plain click keeps opening the built-in view.

## Surfaces (audit)

| Surface | File | Plain click today | Change |
|---|---|---|---|
| Details card current PR row and "Show N more" rows | `apps/web/src/v1/seam/goat2/forge/V1ThreadPrRows.tsx` | right panel PR tab | modifier/middle click opens external |
| Compact chip `#N` and popover switcher items | `apps/web/src/v1/seam/goat2/forge/V1ThreadPrChip.tsx` | right panel PR tab | same |
| Right panel PR list rows | `apps/web/src/v1/seam/goat2/forge/V1PullRequestsSurface.tsx` | right panel PR tab | same |
| Full-screen Pulls list rows | `apps/web/src/v1/seam/goat2/forge/V1PullRequestsRow.tsx` | selects the row | same |
| Branch PR row (details card when no PR is linked) | `apps/web/src/v1/seam/goat2/forge/V1GitActionControlsParts.tsx` `GitBranchPrRow` | right panel PR tab, else `window.open` | same; the fallback now goes through `openExternalUrl` |
| v1 details panel and branch toolbar rows | `apps/web/src/v1/seam/components/chat/ThreadDetailsPrRows.tsx` | `onOpenPullRequest` ignored modifiers | same |
| Detail header | `apps/web/src/v1/seam/goat2/forge/V1PullRequestDetailHeader.tsx` | no card; "Open on host" already calls `openExternalUrl` | none |
| "Open on host" anchors (`target=_blank`) | chip popover, list rows | Electron `setWindowOpenHandler` calls `openExternalIfSafe` (`apps/desktop/src/main.ts`) | none |
| `apps/web/src/pulls/PullsSidebar.tsx` | filters and projects only, no PR rows | | none |

## Design

- New `apps/web/src/v1/seam/goat2/forge/pullRequestExternalClick.ts`:
  - `isExternalOpenClick(event, platform)`: true for a primary click with `metaKey` on macOS (`isMacPlatform` from
    `apps/web/src/ui-state/shortcuts.ts`) or `ctrlKey` elsewhere, and for `button === 1` (middle). Mac Ctrl+click
    (the context menu gesture) and Windows/Linux Meta+click stay plain clicks.
  - `openPullRequestExternallyOnClick(event, url)`: when the click qualifies, `preventDefault` and
    `stopPropagation`, then `openExternalUrl(url)` (desktop `goat2Desktop.openExternal`, web `window.open`; it runs
    `safeHttpUrl` and rejects unsafe schemes, credentials and control characters). A rejected or failed open shows an
    error toast. Returns true so the caller skips the built-in open.
- Each surface: `onClick` asks the helper first; `onAuxClick` handles middle-click.
- Hint: the existing tooltips on the details card current row and the compact chip get a muted second line,
  "⌘-click opens in your browser" / "Ctrl+click opens in your browser" (new key `threadPr.modifierOpenHint` in all 9
  locales).

## Verification plan

- Red-first vitest (`apps/web` `unit`): helper truth table (mac meta, mac ctrl, win/linux ctrl, win/linux meta,
  middle, plain) and component tests on `V1ThreadPrRows`, the `V1ThreadPrChip` chip, `V1PullRequestsRow` and the
  `V1PullRequestsSurface` row: a modifier click calls `openExternalUrl` with the PR URL and skips the built-in open;
  a plain click does the reverse.
- `apps/web` typecheck and `pnpm --filter @goat2/web test`, `pnpm check:ratchets`, `scripts/check-discipline.ts`,
  `v1-lift --check`.

## Status

- P: done (this plan).
- A (codex `xai/grok-4.7` xhigh, round 1): two P1s, both fixed.
  - On macOS Chromium still fires a primary `click` for Ctrl+click under the context menu, so the helper has three
    outcomes: `system` (Mac Cmd, Windows/Linux Ctrl, middle), `ignore` (Mac Ctrl: swallowed, nothing opens) and `app`.
  - `GitBranchPrRow` was missing; wired, and its `window.open` fallback now uses `openExternalUrl`.
  - P2 taken: keyboard activation (`detail === 0`) stays in the app like the switcher's Enter path; the chip switcher
    closes its popover after a system-browser click; `ThreadDetailsPrRows` goes through the same helper.
  - P2 declined, with reason: a failed desktop open already falls back to `window.open`, which Electron's
    `setWindowOpenHandler` sends to the main-process `openExternalIfSafe`; `window.open` with `noopener` always
    returns `null`, so a blocked popup cannot be detected. A URL that `safeHttpUrl` rejects shows an error toast.
  - Unchanged on purpose: markdown PR links keep `useOpenPrLink` / `resolveLinkTarget` (GOAT 1's
    `metaKey || ctrlKey || button === 1`, `apps/web/src/lib/openPullRequestLink.ts:99-103` at v1 `bdd74b94d6`). The
    owner asked for the platform split on PR cards only.
- B: helper `apps/web/src/v1/seam/goat2/forge/pullRequestExternalClick.ts`; tests in
  `pullRequestExternalClick.test.tsx` (red first: 20 system-browser cases failed on all five surfaces before wiring) and
  `V1ThreadPrRows.browser.test.tsx` (tooltip hint visible, screenshot). Tooltip hint key
  `threadPr.systemBrowserClickHint` in all 9 locales.

