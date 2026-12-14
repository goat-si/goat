# New Terminal fills the thread stage

## Goal

The owner requested a choice between a coding session and a terminal. New Terminal should use the available stage and leave saved Spaces intact.

## Baseline and audit

At `d236f43eac01`, `apps/web/src/threads/thread-mode/useThreadMux.tsx:183-187,207-226` sent standalone rows to the drawer and quick openings to a right split. `apps/web/src/mux/useMuxTerminals.tsx:246-250` requested the same split for a new chat. GOAT 1 separated opening from splitting in `apps/web/src/components/chat/usePanelTerminalActions.ts:28-51` at `916b5ccc1b2`. The GOAT 2 change reuses the existing mux stage, title editor and PTY surface.

Mobile source audit at `d236f43eac01` followed `apps/mobile/src/features/terminal/NewTerminalSheet.tsx:235` through `openThreadTerminal.ts:31-42` to `apps/mobile/src/Stack.tsx:793` and `ThreadTerminalRouteScreen.tsx:837`. The route renders its own terminal. No call to `resolveFoldableLayout` from `packages/goat2-client/src/foldableLayout.ts:26-45` was found in mobile. No mobile change.

## Decisions

On `goat/5796812c`, `e1dadb0060` keeps the standalone selection local to the thread visit. A new chat still starts an empty backing thread for the host. Open chat retains its PTY. Closing a live terminal asks for confirmation and returns to the backing chat. A terminal edge drop or a split chord uses the current terminal as the first pane. Under 768 points Spaces remain unavailable. In an existing chat Cmd+J still opens or attaches a terminal beside the chat on desktop, then moves focus between panes. It falls back to the drawer in a narrow chat. In a standalone terminal it returns to chat.

## Verification

- Observed before the fix at `b94141f6bd` with `pnpm --filter @goat2/web test useThreadMux`. Four horizontal splits and two drawer calls failed the six new render checks.
- Observed on the implementation tree committed as `e1dadb0060` with `pnpm --filter @goat2/web test src/mux/ spaces newChatTerminal useThreadMux SidebarTerminals terminal src/test/entryIsolation.test.ts src/i18n/catalogGroups.test.ts`. 383 tests passed across 52 files.
- `pnpm --filter @goat2/web exec playwright test e2e/mux-spaces.spec.ts --workers=2` passed 13 Chromium cases on the demo host. Light and dark captures show one full-stage terminal. `pnpm check:i18n` found no missing keys across nine languages.
- NOT RUN: mobile simulator, device and live host tests. The browser exercises the rendered app with its demo host. Final head checks and reviews are recorded in the PR.

## Entry size and navigation check

At `9ec235988c` the entry budget passed, but the duplicate Open chat key raised compressed entry JS by 3 bytes over `d236f43eac01`. Reusing the existing `chat.openChat` translation and updating the New chat hint across all nine mux catalogs brought the measured entry from 4,822,975 to 4,822,964 bytes raw and from 1,420,661 to 1,420,645 bytes gzip. The thread route adds about 1 KiB gzip within its first-frame budget. A separate Chromium pass on `9ec235988c` verified rename, reselecting the same thread, another thread, bot and settings round trips, and New chat.

## Lifecycle review

The first review found that an interrupted attachment has status `starting` while its PTY may remain live. At `e9968982fc`, `pnpm --filter @goat2/web test useThreadMux` reproduced three missing confirmations and an unused replacement PTY when navigation interrupted restart. The fix requires confirmation until exit is known, releases an unused replacement, retains visited terminal owners in the dock until the list empties, and allows opening from the current native agent view. An already open row in the active Space keeps its existing focus behavior.

Observed after the changes, 17 hook tests passed. Chromium passed the reconnect cancellation case and both themed standalone cases, including the live PTY confirmation path.
