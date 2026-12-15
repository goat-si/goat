# Project memory names and navigation

Base 4f6ac622f7ff220a2d9c3f48b9fdc251c012f131. C3, no wire or path changes.

- apps/web/src/settings/MemorySettingsPage.tsx:90 starts projects open. MemoryFileTree.tsx:362 also treats work/ as open. Replace aliases with canonical keys and save explicit disclosure choices per host in versioned browser storage. Start projects and children closed. Selection, reload and filtering must never mutate those choices. Use a temporary flat match list for local search.
- Group roots and shards by stable project key, never by display name. Keep work notes and unmatched files selectable by original path. Native buttons with visible focus, disclosure state, counts, ellipsis, size and date fit the existing themed tree. Suppress generated IDs in row text even against old hosts. Use localized fallback labels.
- crates/goat2-host-memory/src/memory/labels.rs:40 only handles roots. Resolve members through the same unique catalog slug, falling back to projectName from goat2-memory content labels. Keep root name behavior. Member subtitle identifies the project. Prefer authored title, H1, topic or a readable numbered section. Ignore generated UUID titles and continuation links.
- dream/page_family.rs:594 copies generated titles. Enrich project outputs before transaction hashes and journal staging, including unsplit pages, and normal service edits before store validation. Preserve custom fields, user titles, body, paths, CAS, replay and sync. Never mutate on list or rewrite recovery payloads. No provider or host-core edits.
- Verify legacy read stability, new and updated saves, split/recovery, 32-shard navigation and persisted choices. Run both memory suites, Clippy, formatting, layers, Web unit and Chromium with both themes, catalogs, typecheck, lint, ratchets, bundle and discipline.

## Implementation and evidence

- Gate D-1 on 22a68b169c passed with zero P0/P1. The review found the separate project remember path. Extended crates/goat2-memory/src/store_remember.rs so its original atomic write receives the name too.
- RED on the base implementation with the new tests. The Rust service returned no project subtitle. Chromium rendered 32 rows instead of zero in both themes. The Web unit test also caught work/ reopening projects/.
- Keep generated titles descriptive and numbered without duplicating private facts into persistent metadata. Display the first visible fact dynamically when no authored title exists. Preserve full paths for tooling and tooltips.
- Focused cargo test --locked -p goat2-host-memory --lib project_ passed 7/7. Chromium verified keyboard expansion, selection, filtering and parent/child remount behavior in light and dark. pnpm check:i18n reported zero missing keys in nine catalogs.
- Initial full Rust run failed the unrelated recall prewarm timing assertion under concurrent typecheck. First ratchet run identified the unused folderPrefixForPath export. Removed it after a repository-wide search.
- Use the installed macOS 26.5 SDK for local Rust checks. The default 27 SDK linker rejected libm.tbd. No toolchain or budget change.

## Review corrections

- Review of e49b32ed19 found a P1 in the unsplit dream path. The claim gate correctly rejected removal of the generated title line. The single_legacy_project regression failed with no new claim after reopening. Naming single pages after the gates and before preview and journal hashing made the same test pass (1/1). Family gates still compare the consolidated pages. No gate exemption.
- Added project_ plus 32 hex digits to the old-host display cases. Updated the refresh and removal integration tests to open the now-collapsed category explicitly. MemorySettingsPage.test.tsx passed 15/15.
- The full run passed 320 host tests, including recall, then hit the external source fixture on macOS. Test the system-directory denial on canonical /etc and independently require the symlink error when /etc is a link. No validation code changed.

## Verification

- 07fe5ad00e11a466e623ccce6908a9ff6dd56f76 passed independent round two with zero P0/P1. Both locked Rust suites passed 494 tests, Clippy denied warnings, format and layer checks passed. The Web memory and catalog run passed 130 tests and Chromium passed five. The production build and entry guard passed (1,423,108 gzip bytes). Nine catalogs had zero missing keys. Lint, typecheck, discipline and whitespace checks passed.
- The only ratchet failure was MemorySettingsPage.test.tsx at 1,003 lines. Moved openProjects unchanged into the existing memoryPageTestHarness.tsx, leaving 996 lines. Host core remained 91,477 of 91,495. No cap changes.
- NOT RUN: remote opt-in CI and merge, outside the requested publication scope.
