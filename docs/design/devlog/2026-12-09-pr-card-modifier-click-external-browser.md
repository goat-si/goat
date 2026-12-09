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
- C (codex `xai/grok-4.7` xhigh, round 1 on `e6bb3e56a0`): no P0/P1. P2 fixed forward: middle-button `mousedown` default
  is prevented (Windows autoscroll, Linux primary paste). P3 fixed: tests assert exactly one external open.

## Owner addition: linked pull requests newest first

Symptom: "Linked pull requests (32)" listed #4242 at the top and #4365 at the bottom, and PRs linked after the 32nd
(#4790-#4792) did not appear at all.

Cause: `crates/goat2-host-forge/src/forge/host/thread_links.rs` appends links in link order, and
`crates/goat2-host-core/src/core/card_overlay.rs` projected the card from the front, capped at
`CARD_PULL_REQUESTS_MAX` (32): the card held the oldest 32 and dropped every newer link. `thread_pull_request`
(`crates/goat2-host-forge/src/forge/host/thread_pr.rs`) listed links oldest first too. The web details card took the card's
first entry as the current PR.

Fix:

- Host: both wire projections walk the links backwards. The card reverses before the cap, so the oldest fall off and a
  new link always shows. `thread_pull_request` lists newest link first. The stored order stays link order: the primary
  lookups (`primary_linked_pr`, `rposition`, `vcs_status.rs`) read from its end. Settlement reads "any open / any
  watched", which does not depend on order. Mobile and the v1 client pick the current PR by timestamps.
- Web: `threadCardPullRequestStatus` (`forgeThreadPullRequests.ts`) orders a card newest first by `linkedAt` (so a card
  from an older host is fixed too) and makes the newest open PR the primary, the host's rule. `V1ThreadPrChip` (rows,
  chip and switcher) uses it. `V1PullRequestsSurface`, `ThreadDetailsPrRows` and the right panel keep the host's
  `thread_pull_request` order.
- Contract doc comments are unchanged (they generate TS and JSON schema); the order is documented in host code.

Proof (red first):

- `cargo test -p goat2-host-forge --lib thread_pull_request_lists_linked_prs_newest_first`: before `[4242, 4300, 4365]`,
  after passes; crate 482 passed. Two older tests that asserted link order were updated to newest first.
- `cargo test -p goat2-host-core --lib card_pull_requests_are_newest_first_and_cap_drops_the_oldest`: before the card held
  `[1..32]` with #33 dropped; after `[33..2]`.
- `apps/web` `linkedPullRequestOrder.test.tsx`: on the old chip the rows and chip showed #4242 first (2 failed); after, 6
  passed. `linkedPullRequestOrder.browser.test.tsx` captures before and after.

C-gate round 2 (codex `xai/grok-4.7` xhigh on `c9b69ce345`): one P1, fixed.

- P1: `linkedAt` has whole seconds, and discovery stamps a whole stack in one second. The web sort broke ties by
  reversing the input, which turned a newest-first card oldest first and picked the oldest open PR as primary. Ties
  now keep the host's order (stable sort); a same-second test failed on the old comparator and passes now.
- P2 fixed: re-linking an unlinked PR moves it to the end of the link-order list with a fresh `linked_at`
  (`thread_links.rs` `try_link_thread_pr`), so position order and `linkedAt` agree; the forge test failed before
  (`[4365, 4300, 4242]`).
- P2 fixed: `auto_settle_honors_open_sibling_and_watch_beyond_wire_cap_32` now links the open PR first so it is the one
  the cap drops, asserts it is absent from the card, and settlement still refuses (open, then watched).
- P3 left as is: `pull_request.list` (MCP) sorts by thread and URL, and the contract doc comment does not state the
  order. An older web reads card `[0]` as current, which with this host is the newest link.
- GOAT 1 orders the mini list by chain `max(updatedAt ?? linkedAt)`
  (`packages/v1/source-control-core/src/shared/threadPullRequests.ts:369`); this slice follows the host's "newest link,
  newest open is primary" rule.

