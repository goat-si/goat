# P15-PR1: desktop thread popout windows

## Goal

A person can pop a thread out of the desktop app's main window into its own small window (from the thread menu, the
command palette or the thread header), keep working in it, and dock it back. Closing a browser screencast never
throttles the main window while popouts (or a live phone view) still need it, and a secret revealed in a popout
protects that popout's window, not the main one.

## Baseline & Audit Evidence

Baseline: origin/goat2 at 2a29c661ec (2026-12-12).

Observed in code at the baseline:

- apps/desktop/src/window/backgroundThrottling.ts: the controller toggled every attached window with a bare
  setBackgroundThrottling(allowed) per hold set, and apps/desktop/src/preview/Screencast.ts flipped guest webviews with
  a bare boolean. Any second reason on the same web contents would be undone by the first release.
- apps/desktop/src/main.ts trustedInvoke accepted only windows in appWindows, so a second app window could not reach
  goat2:set-secret-capture (apps/desktop/src/app/SecretCaptureGuard.ts already keys holds by BrowserWindow).
- apps/desktop/src/notifications/desktopNotificationIpc.ts delivered every click to the owner (main) window.
- apps/web: the app is driven by a UiStore persisted to localStorage (apps/web/src/ui-state/uiState.ts), so a second
  window running the full App would overwrite the main window's saved place; apps/web/src/threads/thread-mode/
  ThreadColumn.tsx draws one thread's timeline and composer on its own (the split pane already uses it).
- Line budgets: authored TS files are capped at 1000 lines (scripts/ratchets.json); main.ts was at 999.

## Decisions

- One writer: holdBackgroundThrottlingOff(contents, reason, held) keeps a WeakMap<webContents, Set<reason>> with the
  reasons frame-capture, thread-popouts, phone-live-view and cua-stage, and sets throttling to (no reason left). The
  preview controller counts all its holds as frame-capture; Screencast's guest toggle uses the same reason.
- The popout registry (window/threadPopoutWindow.ts) is pure and Electron-free; the BrowserWindow factory
  (window/threadPopouts.ts) loads with the lazy subsystems chunk, so the desktop boot chunk does not grow with it.
- Popouts are app windows for trust (window/appWindowTrust.ts) but stay out of appWindows, so mainWindow() never
  returns a popout. They get host endpoint pushes through the same window loader (load(win, url)).
- Popout windows have the main window's sandboxed preferences and preload without webviewTag (the built-in browser
  stays in the main window), the same navigation guard, and the page's title.
- The main process maps a notification's cards key to a popout with threadOpenKey, pinned to the web client's
  threadKey format by a source check in threadPopoutWindow.test.ts (no new package dependency for the desktop app).
- Dock back reuses the deep-link delivery to the main window (goat2:thread-popout-close with dock: true).
- Web: main.tsx lazy-loads popout/ThreadPopoutRoute.tsx for /popout/thread/<id>. It mounts no UiStore and none of
  the workspace's app-wide effects (notifications, tray feed, deep links), so a popout never doubles a notification.
- The header entry uses ThreadFrame's existing headerActions slot (left of the window controls, whose order is
  unchanged). Dock back is an icon button with the full label as tooltip so the title keeps the room at 560px.

### Review round 1 (xai/grok-4.7 xhigh FAIL on 7dd1cb5f23; a first Opus 5.5 pass flagged shared drafts as P2)

- P1 fixed: threads opened from a popout (a fork it starts, a timeline link, a banner's child) now resolve like the
  main window's thread view: onStarted runs resolveThreadOpenKey (an ambiguous id fails closed with the same toast),
  onOpenThreadKey keeps an already resolved key, and the main window's deep-link handler marks an unheld remote key
  inferred so RemoteThreadPending can still move it (apps/web/src/desktop/useDesktopBridges.ts).
- Drafts (raised to P1 here: text loss): apps/web/src/composer/composerDraftStore.ts keeps every thread's draft in one
  stored map, so two windows overwrote each other's drafts, and one could put back a draft the other had sent. Each
  window now takes the other's drafts on the storage event and right before it writes, keeping only the drafts it
  changed itself. composerDraftStore.crossWindow.test.ts: 3 of 4 cases failed on the old store, 4/4 pass.
- P2 fixed: a capture ending on a tab that must stay awake forgets its frame-capture reason without throttling the
  tab (forgetBackgroundThrottlingHold); a failed release of the popouts' hold is retried; the hold moves to a new main
  window (mainWindowChanged from createWindow); a popout's navigation stays on its own page and sends any other app page
  to the main window (threadPopoutNavigation), so a popout never becomes a second full app; references whose cards key
  is longer than the deep-link limit (256) are refused, so dock back is always deliverable.

### Review round 1, second reviewer (anthropic/claude-opus-5-5 xhigh FAIL on 7dd1cb5f23)

- P1 drafts: the same finding as above (fixed by the cross-window draft sync).
- P1 outbox fixed: every window's host client saved one stored outbox ("goat2.outbox.v1") from its own memory, so a
  message queued in a popout could be erased by the main window and the reverse. A popout's client now keeps its own
  outbox key ("goat2.outbox.v1:popout:" + cards key) and no card cache (apps/web/src/host/HostProvider.tsx); when a
  popout closes, main tells the main page (goat2:thread-popout-closed) and it takes the popout's kept messages over with
  their clientRequestIds (Outbox.adopt in packages/goat2-client/src/outbox.ts; the host dedupes a resend); at start it
  takes over the outboxes no open popout owns (apps/web/src/desktop/threadPopoutOutbox.ts).
- P2 fixed: the View menu's reload, devtools and zoom act on the focused popout (mainIpc.frontAppWindow); the status
  dot uses --signal-needs for needs-you and neutral ink for failed (FE-COLOR-RESTRAINT-01).
- P3 fixed: popout URLs keep safeAppearance=1 from a safe-mode launch; reconcile leaves windows the capture controller
  never attached alone; an OS thread link to a popped-out thread focuses its popout.

### Review round 2 on 7d1a95e4e4 (final round)

- anthropic/claude-opus-5-5 xhigh: PASS (no P0/P1); both round-1 P1s confirmed fixed.
- xai/grok-4.7 xhigh: FAIL on one P1, fixed forward with a test: an adopted popout message still queued was saved
  but never sent until the next flush. HostClient.adoptOutboxEntries (packages/goat2-client/src/hostClient/commands.ts)
  adopts and flushes; threadPopoutOutbox.test.ts drives a real HostClient and sees the send_input go out.
- P2 fixed: a popout's navigation stays only for its own thread on its own machine (the machine query is compared too),
  and a navigation to another popout's page is refused instead of loading it in the main window.

### Merge of origin/goat2 (2026-12-12, PR #5512 was conflicting)

- origin/goat2 merged into the branch (no rebase): 12 commits, one conflict in apps/web/src/main.tsx (the popout route
  constant next to P14-4a's FIRST_FRAME_WAIT_MS; both kept).
- P13-0's frozen react-effect-hooks-justified ratchet (397) came in with it: the popout page's two justified effects
  are gone. The window title is a React 19 <title> element, and the window-controls overlay class is synced once when
  the popout chunk loads (a popout's page lives as long as its window).
- apps/web/scripts/check-entry-bundle.mjs (P14-4a budget) on the merge: entry JS 9,519,286 B raw / 2,888,295 B gzip
  (budget 9,600,000 / 2,915,000), largest first frame (threads) 9,929,376 / 3,031,030 (budget 10,015,000 / 3,058,000).
  origin/goat2 at the merge: entry 9,514,211 / 2,886,743, threads 9,923,712 / 3,029,291, so this branch adds
  +5,075 B raw / +1,552 B gzip to the entry.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p15_pr1_thread_popout | P15-PR1 lane | this entry | see PR (2026-12-12) |

## Verification Proofs

On the branch tip before push (2026-12-12):

- RED then GREEN: apps/desktop/src/window/backgroundThrottling.test.ts: with the reason map but the old controller,
  "a frame-capture controller release leaves the main window unthrottled while thread popouts hold it" and
  "releaseAll on quit keeps the thread-popouts hold" failed; after routing the controller through the map, 53/53
  passed together with Screencast.test.ts and StayAwake.test.ts.
- RED then GREEN: apps/desktop/src/window/threadPopoutWindow.test.ts "routes a notification click to the popout"
  failed (actual focusCount 0) before desktopNotificationIpc gained focusThreadWindow; 14/14 after.
- apps/desktop full suite (node --test src/**/*.test.ts): 1738 tests, 1732 pass, 0 fail, 6 skipped; the run exits 1
  only on a teardown ENOTEMPTY in src/screen/ScreenTabChromium.test.ts (real Chrome profile dir), whose four subtests
  passed; that file is untouched here.
- pnpm --filter @goat2/desktop typecheck and pnpm --filter @goat2/web typecheck: exit 0.
- apps/web unit: src/desktop/threadPopouts.test.ts plus the thread menu, thread action menu and i18n suites: 13 files,
  125 tests pass.
- apps/web/e2e/thread-popout.spec.ts (Playwright, fake host scene 1NEM-1, desktop bridge stubbed): 3/3 pass; light and
  dark captures of the popout page and the thread menu are the PR's evidence.
- Web bundle (vite build, startup files listed by dist/index.html): base 10,289,671 B raw / 3,129,867 B gzip; first
  commit 10,292,808 B / 3,130,796 B (+3,137 / +929); after review round 1 10,295,131 B / 3,132,086 B (+5,460 B raw,
  +2,219 B gzip). The popout page is its own chunk (ThreadPopoutRoute-*.js, 6.5 KB) and is not among the startup files.
  The startup growth is what must run in the main window: the desktop-only triggers (menu item, header button, bridge
  helper, lazy route stub), the English catalog's new keys (the English catalog ships in the entry for every key), the
  cross-window draft sync, the popout outbox adoption and the popout address parse in HostProvider.
- node scripts/check-web-i18n.ts: 9 languages, 0 missing keys, 0 new hard-coded UI text.

NOT RUN: the packaged desktop app with real popout windows (no Dev app build on this lane machine); the cross-platform
full CI lane (dispatched by the coordinator per batch, never per PR).

## Open Gaps

- The main window's notification coordinator does not yet treat a popped-out thread as on screen, so it can still
  notify for a thread the person is reading in a popout; the click focuses that popout and is not delivered to the main
  page, so the coordinator's per-click bookkeeping (closing its handle, dropping the ask banner entry) waits for the
  thread's next card change or a newer banner with the same tag. Next step: publish the popout list to the main
  renderer (goat2:thread-popout-list exists), add it to threadsOnScreen and let a focused-elsewhere click run only the
  bookkeeping.
- Read state (read baselines) follows the main window's UiStore only; a thread read in a popout is marked read when
  the main window shows it.
- phone-live-view and cua-stage are reserved reasons with no caller yet; their windows adopt
  holdBackgroundThrottlingOff when they land.
- Drafts beyond the stored budget (50 drafts or 1.5M characters) now leave memory at the next write instead of at the
  next reload; near-simultaneous writes from both windows within the storage propagation delay can still drop the
  first writer's newest draft (per-key updatedAt or tombstones would close it). P3.
- An adopted message the main client already saw accepted stays "unconfirmed" with Resend until the thread's next
  accept line (the host dedupes a resend); a popout's write in its last milliseconds may not reach the main page's
  read of its outbox. P3.
- A goat-thread link names a raw id, so it focuses only a local thread's popout (the main window resolves raw ids the
  same way); zoom applies per origin, so zooming a popout zooms every app window. P3.
- The popout chrome uses px values for its 40px title bar and pill like ThreadFrame does (P3, fix forward with shared
  title bar tokens).
- P3, not done here: popouts do not forward trackpad scroll-end, the devtools close shortcut, zoom-changed button sync
  or did-fail-load handling as the main window does; the cascade counts open popouts, so after closes a new popout can
  land on a live one. Prompt history and mention usage are saved whole from each window's memory, so two windows can
  drop each other's newest recall entries (no unsent text: the prompt stash re-reads storage before every change).
- Each popout runs its own host client and websocket (up to 8 more per app instance).
- A popout is a full app window with the trusted bridge and the host endpoint, as the main window is (it loads the
  same web UI); its navigation, window-open and webview are locked as described above.
