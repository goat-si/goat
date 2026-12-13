# Files View Base/Root Folder Switcher (C4)

## Goal
Allow switching the base/root folder browsed in the Files panel to another folder (local or remote Pen 2 machine) while preserving fail-closed path containment, symlink safety, secret/binary/zero-exfil protections, per-thread isolation, and a 1-click Reset back to the default workspace root.

## Architecture & Security Decisions (C4)
- **Zero wire/contract breaks & 0 net prod lines in `crates/goat2-host-core/src/`.**
- **3-mode Files root (`apps/web/src/files/filesBrowseRoot.ts`, `V1FilesSurface.tsx`):**
  1. `default` (`activeRoot === defaultCwd`): full workspace mode (editable, watch, git status, path search, New folder, native drag).
  2. `workspace-subdir` (`activeRoot` strictly inside `defaultCwd`): keeps `cwd = defaultCwd`, lists via `baseDirectory = subRel`, keeps opened files workspace-relative (writable + Live WYSIWYG), prefixes `onCreateFolder` and native drag inside `subRel`, and strips `subRel/` from `createWorkspaceFolder`'s returned path so newly created folders select/focus cleanly.
  3. `external` (`activeRoot` outside `defaultCwd`): keeps `cwd = defaultCwd` and passes `baseDirectory = activeRoot` + `threadId` uniformly on BOTH local and remote threads so worktree checks pass and host `ExternalDocumentRead` / `MediaAsset` policies enforce identically everywhere. Read-only: disables editing, New folder, native drag, git status, and file watching; external `.html` opens as read-only source (`FilePreviewPanel.tsx`).
- **Rust Host Hardening (`crates/goat2-host-assets/src/`):**
  - `files/paths.rs`: shared cross-platform `has_raw_parent_dir_segment` / `has_raw_parent_dir_segment_on` catching POSIX `..` and Windows dot/space/ADS variants (`.. `, `...`, `. .`, `..:$DATA`), also reused by `assets/host_media.rs`.
  - `files/list.rs`: rejects control chars early, rejects raw parent-dir segments on raw `trimmed` after `guard.hits_candidate_for`, and sets `allow_external_files = !folder.is_host_outside` so symlinks under switched outside-repo browse roots cannot escape `folder.real_root`.
  - `files/file_io.rs`: rejects control chars early and rejects raw parent-dir segments on raw `requested` after `guard.hits_candidate_for`.
- **UI & Remote Parity (`apps/web/src/files/FilesRootSwitcher.tsx`):**
  - Flat borderless `DESIGN.md` trigger in the Files header (before the right-aligned tree toggle) + immediate 1-click `Reset to workspace root` button when a custom root is active.
  - Lazy popover body (0 idle cost, `useImeSafeFormProps`, callback-ref cleanup cancelling pending debounce/validation RPCs on unmount, 0 React Compiler bailouts, 0 `useEffect` additions).
  - Quick choices: default workspace/worktree root, project root (for worktree threads), parent folder (`..`), host-validated arbitrary path input with `browse_directory` autocomplete (`machine: remoteMachine` on remote Pen 2 threads; graceful `remote_outdated` notice), Electron native `pickDesktopFolder` on local threads only, known projects on that machine (`useHostProjects(remoteMachine)`), and per-machine isolated recent custom folders.
  - Per-thread override stored in a bounded `useSyncExternalStore` map keyed by `${threadId}::${surfaceId}::${defaultCwd}`.
  - All 9 web locales updated (`files.rootSwitcher.*`).

## Reviews (Dual A-Gate + Dual C-Gate)
- **A-Gate Security (`Gemini 4 Neon`)**: surfaced raw `..` on UNC/network paths, Windows dot-space/ADS variants, native drag containment on custom roots, Windows open-file watch skip, `FileBrowserPanel` remount + `useDirectoryEntries` rerun reset, concurrency slot leak prevention, and external `.html` handling. All resolved.
- **A-Gate Architecture/UX (`Claude Opus 5.5`)**: surfaced P0 New folder placement in custom roots, 3-mode in-workspace subfolder writability, `selectedPath` mapping, `useSyncExternalStore` for React Compiler safety, and `DESIGN.md` flat borderless trigger styling. All resolved.
- **C-Gate Security (`Gemini 4 Neon`)**: **APPROVE** (0 P0, 0 P1; P2/P3 fixes applied: strip `subRel/` from `onCreateFolder` result, collapse `.` segments in `normalizeBrowseRootPath`, cancel in-flight validation on unmount, include `threadId` in scope key).
- **C-Gate Architecture/UX (`Claude Opus 5.5`)**: **APPROVE** (0 P0, 0 P1; P2/P3 fixes applied: strip `subRel/`, unmount validation cancel, POSIX `...` folder compatibility).

## Verification Proofs
- RED -> GREEN Rust: `cargo test -p goat2-host-assets` (`288 passed, 0 failed, 1 ignored` unit + `12 passed` html_csp + `6 passed` write_gate; new `browse_root_containment_blocks_traversal_and_escaping_symlinks` failed RED before fix and passed GREEN after).
- Rust static checks: `cargo fmt --check`, `cargo clippy -p goat2-host-assets --all-targets -- -D warnings`, `python3 scripts/check-layers.py --manifests` — all PASS.
- Web tests: `pnpm --filter @goat2/web test src/files/filesBrowseRoot.test.ts` (`6 passed`), `pnpm --filter @goat2/web test:browser src/files/FilesRootSwitcher.browser.test.tsx src/files/V1FilesSurface.browser.test.tsx src/components/files/useDirectoryEntries.browser.test.tsx` (`28 passed`, 0 failed).
- Web static & bundle checks: `pnpm -r typecheck`, `pnpm check:i18n` (9 locales, 0 errors), `pnpm check:ratchets` (0 React Compiler bailouts, 0 unwired seams, 0 regressions), `pnpm lint:oxlint` (0 warnings, 0 errors), `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` (`2,866,050 B` gzip threads / `2,911,942 B` gzip with terminal drawer, under `2,960,000 B` cap).
- Live Chromium verification (`http://127.0.0.1:4179/?fake=1NEM-1` Light + Dark): switched root from workspace to another project, verified non-default root state + 1-click Reset back to default workspace root with 0 page errors, and captured Light & Dark screenshots.
- `NOT RUN:` Windows runtime execution (`C:\`, UNC, NTFS) — covered by cross-platform pure unit tests in Rust (`has_raw_parent_dir_segment_on`) and TypeScript (`filesBrowseRoot.test.ts`); full `ci:full` / `ci:*` opt-in labels intentionally omitted during `20261213.4` merge freeze (`merge=false`).
