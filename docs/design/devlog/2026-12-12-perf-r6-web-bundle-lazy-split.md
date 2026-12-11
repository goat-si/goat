# Perf-R6: web initial bundle diet and lazy loading of on-demand surfaces

## Goal
Make the web app's cold start parse less JavaScript before the first frame, without changing what the person sees:
surfaces that only appear on demand (dialogs, the open command palette, first-run onboarding, the bot inspector) load as
their own chunks, each with a fallback that holds its place (no blank frame or layout jump) and a visible retry when the
chunk does not load. TS-only, zero Rust edits; the pinned-thread drag and custom bot design paths are untouched.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` @ `ed6cc456f9` (observed 2026-12-12). Branch `goat2_perf-r6-web-bundle-lazy-split`.
- Measurement (observed): a scratch-only Vite config wrapping `apps/web/vite.config.ts` recorded each chunk's modules
  and static importers in `generateBundle`; the initial load is the entry chunk plus its static import closure.
- Baseline bundle (observed, `vite build`): one entry chunk of 10,941,229 B (3,334,957 B gzip) that statically
  imports only the rolldown runtime, so the cold start fetched 2 JS chunks and parsed ~10.9 MB. 558 chunks in total.
- Ten largest chunks at baseline (raw / gzip, KiB):

  | Chunk | Raw | Gzip | Initial |
  |---|---|---|---|
  | `index` (entry) | 10,684.8 | 3,256.8 | yes |
  | `heic-to` | 2,925.0 | 716.8 | no |
  | `ru` (Shiki grammar) | 1,847.5 | 233.5 | no |
  | `ja` (locale) | 1,167.8 | 194.0 | no |
  | `ko` (locale) | 992.2 | 181.5 | no |
  | `SettingsRouteContent` | 855.9 | 239.7 | no |
  | `ru` (locale) | 848.6 | 150.8 | no |
  | `zh` (locale) | 842.1 | 174.8 | no |
  | `emacs-lisp` (Shiki grammar) | 771.5 | 194.2 | no |
  | `cpp` (Shiki grammar) | 767.1 | 52.0 | no |

- Brief vs code (observed): `apps/web/src/files/FileMarkdownWysiwyg.tsx` was already its own chunk (dynamic import in
  `components/files/FilePreviewPanel.tsx`), `settings/memory/MemoryEditor.tsx` already rode the lazy
  `SettingsRouteContent` chunk, and Media Studio (`MediaStudioMode`) was already lazy in `app/Workspace.tsx`.
  TipTap core and ProseMirror stay in the entry because the composer (`composer/ComposerPromptEditor.tsx`,
  `composer/composerChipNodes.tsx`) is built on them and renders in the first frame.
- What actually kept on-demand code in the entry (observed, rendered pre-minify size each cut removes alone):
  `ui-state/v1Navigation.ts` importing one path constant from `settings/MachinesSettingsPage.tsx` (296 KiB);
  `components/CustomSnoozeDialog.tsx` with react-day-picker, date-fns and their locales (316 KiB);
  `palette/command-palette/OpenCommandPaletteDialog.tsx` (258 KiB); `onboarding/FirstRunIdentityGate.tsx` statically
  importing the welcome flow and identity editor (237 KiB); `bot-home/BotInspector.tsx` (190 KiB);
  `updates/UpdateEverythingDialog.tsx` (129 KiB); `fleet/AddMachineDialog.tsx` (137 KiB); and
  `preview-sessions/PreviewSessionStack.tsx` importing one hook from `browser/Goat2BrowserHost.tsx` (206 KiB), which made
  `surfaces.ts`'s existing `lazy()` of the browser host ineffective.

## Decisions
- Reuse the existing P4-C machinery: `deferredSurface` (`apps/web/src/deferredSurface.ts`) for every split, and
  `ENTRY_FORBIDDEN_MODULES` (`apps/web/entryIsolation.ts`) as the regression guard, which fails `vite build` on the real
  bundle and `src/test/entryIsolation.test.ts` on the source graph. Each new split adds its module there.
- `deferredSurface` gains a `pending` view: the bot inspector keeps `BotPanelSkeleton`, the same skeleton
  `DeferredMount` shows on its first commit, until its chunk is there, so the panel never blanks.
- Failure views: `DeferredLoadFailedNotice` (in place, for the palette body and the bot inspector) and
  `DeferredLoadFailedToast` (an error toast with Try again, for dialogs and overlays that hold no place). Both reuse the
  translated `app.chunkLoadFailed` and `app.errorBoundary.tryAgain`, so no new strings.
- Intent prefetch: the palette body joins `preloadDeferredSurfaces` (idle after the first frame) so Cmd+K finds it
  loaded; Fleet Update triggers prefetch on pointer enter and focus, and the modal mounts on its first open (its probe only
  runs while open) and stays mounted for the close animation; the snooze and Add a machine dialogs fetch when requested.
- The identity editor's backdrop moved into its deferred chunk, so the scrim never shows without its card.
- Not split, on purpose: `PreviewSessionStack` (its hooks and side effects run on every started thread),
  `PersistentThreadTerminals` (restores open terminals at boot; a deferred drawer could pop in), English translations
  (first-frame text) and TipTap core (the composer).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_perf-r6-web-bundle-lazy-split` | Perf-R6 lane | web entry split, TS-only | from `ed6cc456f9` (2026-12-12) |

## Verification Proofs
Bundle, same machine, `vite build` of `ed6cc456f9` against the branch:

| Metric | Before | After | Change |
|---|---|---|---|
| Entry JS raw | 10,941,229 B | 9,996,998 B | -944,231 B (-8.6%) |
| Entry JS gzip | 3,334,957 B | 3,063,852 B | -271,105 B (-8.1%) |
| JS chunks fetched before first frame | 2 | 2 | 0 |
| Dynamic imports from the entry | 64 | 72 | +8 |
| Chunks in total | 558 | 579 | +21 |

Cold load, Playwright Chromium, prototype builds (`build:prototype`) served by a static file server, `/?fake=1`, cache
off, 1440x900, median of 7 runs after one warm-up, alternating builds. "UI ready" is the first `[data-frame]` or
`[data-new-bot]` in the DOM; TTI is approximated as the end of the last long task before a 2 s quiet window after FCP.

| Metric | Before (1x CPU) | After (1x CPU) | Before (4x CPU) | After (4x CPU) |
|---|---|---|---|---|
| DOMContentLoaded | 319 ms | 301 ms | 921 ms | 871 ms |
| UI ready | 401 ms | 384 ms | 1,260 ms | 1,206 ms |
| FCP | 476 ms | 464 ms | 1,468 ms | 1,412 ms |
| TTI (approx.) | 476 ms | 464 ms | 1,604 ms | 1,515 ms |
| Long-task time before UI ready | 293 ms | 287 ms | 1,226 ms | 1,187 ms |
| JS decoded before UI ready | 11,257,958 B | 10,417,931 B | 11,257,958 B | 10,417,931 B |

The after build fetches 8 JS files before UI ready against 5: the demo host's own chunks plus the bot inspector, which
now arrives right after the first commit behind its skeleton.

Light and Dark screenshots of `/?fake=1` before and after, at rest and with the command palette open, match visually
with no page errors.
