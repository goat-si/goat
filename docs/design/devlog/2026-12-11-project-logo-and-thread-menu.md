# 2026-12-11 Project logo or folder, and a grouped thread row menu

Owner request (2026-12-11): retire two GOAT 1 / T3 leftovers. A project without a chosen icon drew a coloured
two-letter monogram of its title (the purple "G2" box); it should show the repository's own logo when there is one,
else a plain folder. The thread row menu listed up to 16 rows with Copy thread twice and an unaligned Clear session.

Base: `origin/goat2` at `4501a5b370`. Branch `goat2_fix-ui-project-logo-folder-and-thread-menu`.

## Decisions

- **Logo discovery stays client side.** A new host frame needs a line in the exhaustive `Command` match of
  `crates/goat2-host-core/src/core/commands.rs`, and goat2-host-core must stay +0. The host already has the two
  confined frames needed: `workspace_list_entries` and `workspace_asset_url` (workspace root confinement, symlink and
  sensitive path checks, SVG under a locked CSP). `findProjectLogoPath` (`packages/goat2-client/src/shared/projectFavicon.ts`)
  lists the root, `public/`, `apps/*/public/` (8 at most, by name) and `assets/` for `favicon.*`, `logo.*`, `icon.*`:
  one listing for a plain repository, at most 3 + 8. A project's `faviconPath` wins and skips listing.
- **Web** (`apps/web/src/assets/projectLogo.ts`) reads the minted file at most 512 KiB into a `blob:` URL shown in an
  `<img>`; a refusal, a non-image or a bigger file is the folder. A safe inline `data:image/` answer (no SVG) is used
  as is. Another machine's project keeps the folder (its files are there; not wired in this slice).
- **Mobile**: the `project-favicon` asset fell to `AssetPreviewTypeValidationError` in
  `packages/client-runtime/src/goat2/mediaMethods.ts`, so no logo ever loaded on GOAT 2. It now resolves the same way;
  the mobile loader's source cap is the shared 512 KiB. The fallback is the existing folder symbol; chips show no
  project glyph instead of a monogram.
- A chosen monogram or emoji stays. Settings > Projects' badge and the editor's reset show the folder.
- **Row menu** (`apps/web/src/sidebar/threadMenu.ts` `arrangeThreadMenu`): Pin, Mark done, Snooze, Rename / Find,
  Fork, More / Copy, Clear session / Archive, Delete. More holds New chat on <branch>, Regenerate title, Mark unread,
  Filter by <project>, Auto-settle, Project settings and any action not placed, so nothing becomes unreachable. Copy
  holds Thread link, Thread ID, Path, Branch. This replaces the first-class Copy thread of 2026-12-10.
- **Renderer** (`apps/web/src/contextMenuFallback.ts`): 14px glyphs, and an empty icon slot for a row without a known
  glyph when its siblings have one. Clear session's `rotate-ccw` (and `more-horizontal`, `link`) added to
  `CONTEXT_MENU_ICONS`.

## Verification (at the branch head)

- Fail before / pass after: with the base sources and the new tests, `mediaMethods.projectLogo.test.ts` 3/3 fail,
  mobile `ProjectFavicon.test.tsx` + `projectIcon.test.ts` 2 fail, web `threadMenu.test.ts`,
  `contextMenuFallback.iconColumn.test.ts`, `ProjectsSettingsPage.test.tsx` 5 fail (web `ProjectFavicon.test.tsx` cannot
  load against the base file, which imports the removed `projectIdentity.ts`). All pass at the head.
- Suites: web unit + unit-compiled 1079 files (7 failures fixed by opening More where those flows now go);
  `packages/goat2-client` 204 files / 1960 tests; `packages/client-runtime` 426 / 4821; `apps/mobile` 959 / 8853.
- `pnpm -r typecheck`, `pnpm check:ratchets` (host-core-src-lines 119680/119680), `pnpm check:i18n` (9 languages,
  0 missing), `python3 scripts/check-layers.py --manifests`: exit 0.
- Playwright against the fake host: `remote-reports-ux`, `snooze-options-link`, Regenerate title pass; 24 other
  boards/boards-thread specs fail the same way on `4501a5b370` (pre-existing; checked on the base).
- Screenshots (light and dark, fake host 1NEM-1): the goat project row shows its logo, the others a folder; the row
  menu has 11 rows, every label starts at the same x, rows are 28px.

NOT RUN: Rust tests (no Rust changed). Desktop packaged-app pass (the change is web code the desktop app loads).
A real-host logo pass for a remote machine's project (out of scope: remote projects keep the folder).
## Review

Codex gpt-6.1-terra (high), review thread thr_261e45874d8f6a453f734e52ca1921a0 on `9bc5b58c34`: no P0/P1, six P2.
Fixed in `fix(web): keep a chosen project symbol...`: a chosen Lucide symbol is drawn in the sidebar again, and
blob URLs are owned per logo resource. Fix forward (P2): mobile's favicon cache falls back to the remote URL when the
loader refuses an oversized file (`packages/client-runtime/src/projectFaviconCache.ts`), hosted web refuses SVG and
buffers before the logo cap (`apps/web/src/hosted/hostedHttp.ts`; discovery does not then try a PNG beside the SVG),
a failed lookup stays cached until the asset cache clears (`apps/web/src/assets/assetUrls.ts`), and
`workspace_asset_url` allows a symlink to non-secret media outside the root (host rule shared with the Files viewer).
