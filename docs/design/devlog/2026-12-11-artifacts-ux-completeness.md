# Artifacts UX and lifecycle completeness (2026-12-11)

Lane: Artifacts UX and lifecycle. Base: `origin/goat2` at `bd88d646c7`. Class: C4 (public wire contracts,
store schema migration, phone policy, peer forwarding) with C2 UI slices on top.

## Problem

People could view artifacts and pin versions, but they could not rename, star, edit, delete or save an
artifact back to a project from any UI. Phones and the hosted web stopped at "use the desktop" for every
change, and the lists needed one `artifact_get` per row to show pins.

## Contract (written first, locked before the slices)

`ArtifactRecord` gains three optional fields, all omitted by older hosts:

| Field | Meaning | Wire when unset |
|---|---|---|
| `starred` | the person's bookmark on the whole artifact, apart from version pins | omitted (reads false) |
| `versionCount` | versions kept now, pinned and rolling | omitted (unknown) |
| `pinnedCount` | kept versions that are pinned | omitted (reads 0) |

New UI commands on the closed `ClientFrame` union, each with optional `machine`:

| Frame | Fields | Answer (`command_result`) |
|---|---|---|
| `artifact_delete` | `artifactId`, `expectedVersion` | `artifactDeleted` {artifact, replayed} |
| `artifact_rename` | `artifactId`, `title` | `artifactDetail` |
| `artifact_update` | `artifactId`, `expectedVersion`, `text` | `artifactWrite` |
| `artifact_set_starred` | `artifactId`, `starred` | `artifactDetail` |
| `artifact_save_to_workspace` | `artifactId`, `version?`, `threadId`, `path`, `overwrite?` | `artifactSaved` {artifactId, version, path, bytes, overwritten} |

Rules:

- Rename trims, keeps 1-200 characters (`ARTIFACT_MAX_TITLE_CHARS`), refuses control characters, adds no
  version, bumps `updatedAtMs` and publishes `artifact_updated`.
- Star adds no version and leaves `updatedAtMs` alone (starring does not reorder "Updated"); it publishes
  `artifact_updated`. Stored in a schema v4 column `artifacts.starred`.
- Delete goes through the existing `ArtifactStore::delete` with `expectedVersion`, the hold check and the
  UI request ledger; it publishes `artifact_updated` with `deleted: true`.
- Update is a full-text replace through the existing `ArtifactEdit::Replace` with `expectedVersion`
  (`version_conflict` when stale).
- Save to workspace resolves the roots of `threadId` the way `artifact_promote` does, refuses absolute
  paths, `..`, any link on the way, `.git`, and an existing file unless `overwrite`
  (`conflict` / `file_exists`); it writes through a temporary file and a rename. Local UI only.
- Phone and hosted web: delete, rename, restore, update and set_starred on this host need
  `orchestration:operate`; save_to_workspace and every `machine: Some` form stay local UI only.
- Peer RPC forwards all five, with closed field lists, under the existing artifacts thread command kind.
- MCP gains `artifact.rename` so agents and people share the same rename.

## Slices

1. Contracts and generated TypeScript (lead): this file's contract, fixtures, `goat2-contracts` tests.
2. Rust host (store v4 migration, host-core UI commands, MCP rename, peer validation and forwarding,
   phone policy, surface parity), red-first tests.
3. Web and desktop: shared feed, api helpers, Studio filters and bulk actions, viewer action bar, inline
   edit and conflict recovery, version banner, sidebar shelf, palette and shortcuts, i18n.
4. Mobile: client-runtime methods, full-screen viewer with a bottom action bar, list filters and row
   actions.

## Progress

- Contract written and locked; three slices (Rust host, web, mobile) built on it, then a web continuation and a
  web polish pass after the lead's visual audit.
- `origin/goat2` merged once (`233a0f52b8`): upstream had moved the UI artifact commands to
  `crates/goat2-host-core/src/core/commands/artifact_ui.rs` and the MCP handlers to `goat2-host-mcp-dispatch`; the
  lane's arms, `save_refusal` and MCP `artifact.rename` were carried into those homes.
- Independent review of `2601e6e01f` (one round): APPROVE, no P0/P1; both P2 findings fixed with tests before the PR.

## Decisions during the build

- **Save to workspace on Windows is refused** (`unsupported_platform`). The Unix path opens every folder
  relative to the held workspace handle (`openat`, no link following) and publishes from a temporary file. A
  Windows path that checks a folder and then writes by name would let a folder swapped in between redirect
  the write, so the host refuses until an anchored Windows write exists.
- **Names another system reads as `.git` are refused everywhere**: a trailing dot or space, `git~N`, and a
  colon (an NTFS stream), besides `.git` in any case, `..`, absolute paths and links.
- **A save without overwrite publishes with link-then-unlink** of the temporary file. A rename would replace a
  file that appeared in between; a link fails instead, so nothing is clobbered. `overwrite` uses rename. A
  volume without hard links refuses the save.
- **Save refusals carry a stable reason**: `file_exists` (conflict), `invalid_path`, `no_workspace`,
  `unsupported_platform`, `write_failed`.
- MCP `artifact.rename` is listed in the catalog, the agent instructions, the instruction catalog groups and
  the engine tool inventory.
- **The Studio shortcut is `artifacts.open` on mod+alt+l**, a remappable keybinding command. Mod+Shift+A is
  `composer.mode` everywhere outside a terminal, so taking it would have broken an existing binding.
- **A conflicting edit never re-bases silently.** After `version_conflict`, Open latest shows the latest text beside
  the draft; Save stays disabled until the person picks Use latest or Keep my draft over vN (review P2).
- **A complete re-list tombstones what it no longer lists**, so a viewer open on an artifact deleted while the client
  was away closes into the deleted state; a re-list cut short by the page cap tombstones nothing (review P2).
- **Mobile loads the share module on use**, keeping `expo-sharing` out of app start.

## First-failing evidence

| Behaviour | First failing proof |
|---|---|
| v3 store upgrades to v4 | `no such column: starred` before the migration |
| version and pin counts on records | `left: None, right: Some(1)` |
| phone delete under operate scope | refused as local UI only before the policy change |
| peer forwarding of the new frames | closed-frame refusal of `artifact_delete` |
| WS rename reaches the store | `not an artifact command` |
| MCP `artifact.rename` | `unknown_path` |
| Windows aliases of `.git` refused | `.git./config` was written |

Where a test was written with its code, a deliberate break (applied, run, reverted) proved the test catches a
regression: rename without title validation, star as a no-op, star bumping the updated time, and `.git`
allowed each made their test fail. Dropping the overwrite guard or the first `..` check did not, because the
link publish and the component walk enforce the same rule a second time.

Two mobile test files fail identically on the base `bd88d646c7` (`threadActivity.test.ts`, the media
generation fold, and `thread-settings-sheet-state.test.ts`); this lane touches neither them nor their
imports.

## Verification

All on `6f8ebf69f1` (the final head adds only this devlog):

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy` on the 11 changed crates and `goat2-host`, `--all-targets -D warnings` | clean |
| `cargo test` on the 11 changed crates | 4387 passed, 0 failed, 4 ignored |
| `cargo test -p goat2-host` artifacts_ws, artifacts_mcp, remote_thread_view, artifacts_render, artifacts_store_switch | 81 passed, 0 failed, 1 ignored |
| `pnpm -r typecheck` | clean |
| web unit suite (`2601e6e01f`, before the two review fixes) | 6931 passed, 1 skipped |
| web artifact, shortcut and keybinding tests (final head) | 161 passed |
| Playwright `e2e/artifacts.spec.ts`, `e2e/artifacts-lifecycle.spec.ts` | 28 passed |
| `pnpm --filter @goat2/client test` | 1931 passed |
| client-runtime `session.test.ts` | 27 passed |
| mobile unit suite | 8778 passed, 1 skipped |
| `pnpm check:ratchets`, `check:parity`, `check:i18n` | clean |
| `check-layers.py`, `check-discipline.ts origin/goat2 HEAD` | ok, 0 findings |

`checkpoint_stop_tests::a_run_stopped_after_editing_files_keeps_its_turn_diff` failed once under load in an
earlier run (a stop racing a completing run) and passed alone and in the final run; this lane does not touch it.

NOT RUN: Windows save-to-workspace (refused by design; the Windows cross-check of `goat2-host-assets` needs the
Windows SDK headers this Mac lacks, so CI's Windows check covers compilation). iOS simulator and Android emulator
proof of the mobile viewer (the paired-host seed has no artifacts yet; the coordinator captures it). Full
`goat2-host-device` tests (not run on this machine by rule). Packaged-app run against a live host.

## PABCD polish cycle (2026-12-11)

One Plan, Audit, Build, Check, Done cycle on the Artifacts page after the redesign and polish pass, from `97fefac3af1`.
The brief ruled out other models and subagents, so the PABCD architect and independent audit roles were done by the
implementer as a skeptical self-audit; that is a consultation gap, recorded here.

### Plan: capture matrix

The demo host (`?fake=artifacts`, `?fake=artifacts-fleet`) was rendered with Playwright at 1440x900 and 1024x768,
Light and Dark, English and Korean, with spot checks at 768 wide (English Light, Korean Dark) and in Japanese at 1024:
the Studio with HTML (another machine's), Markdown and Mermaid artifacts open, Code and Diff, an older version, the
filter popover, the last row's menu, keyboard focus on a row, a newer version written during an edit, the conflict and
its latest text, Select mode with two chosen, Recent, the empty state, an offline machine in the viewer and in the
filtered list, and a thread's right panel artifact tab at 1440, 1280 and 1024 (Preview and Code). Capture scripts lived
outside the repository; every capture was opened and read, and header, title and segment boxes were measured.

### Defect ledger (kept after the audit)

| id | sev | defect | rule | fix |
|---|---|---|---|---|
| L1 | S1 | A thread's side panel (383px at a 1024 window) drew the artifact title 0px wide, broke Preview/Code/Diff one glyph per line and pushed More and its menu past the panel; at 539px the segments still wrapped | header must not overflow, actions collapse into More; WCAG 1.4.10 | the viewer is an inline-size container: under 48rem pin, star, copy and download move into More; under 30rem the view switch takes its own full-width row; segments never wrap |
| L2 | S1 | the keyboard ring on a list row was clipped to its corners by the scrolling list | WCAG 2.4.7 | inset ring |
| L3 | S2 | a mouse click on a list row left a focus ring on the viewer's version picker (the panel focused its first control) | focus only where the person put it | the viewer body is the panel's focus default (`tabIndex -1`, `data-workspace-focus-default`), as the conversation timeline is |
| L4 | S2 | Korean 미리 보기 / 코드 / 변경 사항 broke mid-word in the Studio at 1024 | Korean line breaking | same as L1 (`nowrap`, `keep-all`) |
| L5 | S2 | an older version stacked the header into three rows (a lone ink Restore, then the status with a bordered Back to latest) | the owner's rejection of a triple-stacked header | one quiet row: status, ghost Back to latest, ink Restore as vN |
| L6 | S2 | during an edit conflict "Open latest" showed twice (header and body) and stayed after the latest text was open | one recovery path (UX-STATE-01) | the header notice yields to the body's conflict and latest text |
| L7 | S2 | inline edit: unpadded textarea in the UI font at a fixed height, Save and Cancel as touching bordered boxes, the latest text unframed | DESIGN 8.1 code font; ink primary | one toolbar (ghost Cancel, ink Save), the draft in the code font filling the body, the latest text in a framed code well |
| L8 | S2 | the Code tab put the renderer's code card inside another bordered card | DESIGN 3.4 NO 6 | the Code tab is an open canvas with one code well and a ghost Edit |
| L9 | S3 | row and viewer menus and tooltips were code-well boxes without overlay elevation | DESIGN tier 5 (L3 overlay) | the shared overlay surface, rim and shadow; a divider before Delete; the trigger's tooltip hides while its menu is open |
| L10 | S3 | the row's More drew a bordered box inside the selected row's keycap | FE-PILL-NEST-01 | ghost glyph |
| L11 | S3 | the pin glyph was 13px beside 15-16px siblings | ICON-SYSTEM-01 optical size | 16px |
| L12 | S3 | Recent listed bare titles, unlike every other artifact row | consistent row grammar | kind, title over version and age, and the machine when it is another one |
| L13 | S3 | ghost buttons, filter rows, Recent and bulk buttons hovered with no 90ms leave | MOTION-HOVER-01 | 0ms in, 90ms out |
| L14 | S3 | Select mode's checkboxes used the browser's accent hue | FE-COLOR-RESTRAINT-01 | `accent-color: var(--fg-primary)` |
| L15 | S3 | "v3 available" was vague (ko 사용 가능, ja 利用できます and zh 可用 read as translationese); zh and ja described Keep my draft as overwriting or saving; ko and ja read "viewing v2 of v3" backwards; ko glued particles to version numbers (버전 2을, v4(으)로) | copy process, Korean UX writing | a newer-version label in all 9 locales; ko, ja and zh keep-draft and viewing lines; ko pin, restore and restored labels without a particle on the number |
| L16 | S3 | e2e specs wrote screenshots to one Mac's home folder | repository hygiene | back under `e2e/.results` |
| L17 | S3 | the filter popover ran over the rail (left edge 30px, sidebar 53px); its e2e looked for it inside the sidebar although it renders in a portal, so the test could never pass | the lane's own rule that the popover stays over the sidebar | 13rem wide; the test finds the portaled popover and keeps its bounds check |
| L18 | S3 | found in the after captures: at 768 the narrow sidebar wrapped a row's meta onto two lines ("3 hours / ago") | ROW-TRUNCATE-01 | one meta line with an ellipsis |

L17 began as dropped (D2 below, no rule) and was kept once the e2e run showed the lane's own written rule; its test
selector was corrected while its bounds check stayed the same.

### Dropped in the audit, and why

- The Studio shows a tab strip once a second artifact opens, moving the viewer header down 40px. That is established,
  tested behaviour ("a second artifact opens as another tab of the same full-width panel"); changing it would reorder
  established controls. Open question for the owner: should a sidebar click in the Studio replace the open artifact?
- The first Code tab shows an empty code block for about a second while the shared highlighter loads: the shared chat
  renderer's behaviour, outside this page.
- "No artifacts yet." in both the sidebar and the well: each region states its own emptiness.
- Copy and download stay enabled while the owning machine is offline: they fail into a notice, never a dead end.
- Bulk Delete stays neutral: color is reserved for the destructive confirmation.
- An HTML artifact stays white in Dark: that is the artifact's own content.

### What changed

`ArtifactViewer.tsx` (container-folded header with compact More items, one-row version banner, single Open latest,
edit toolbar and framed latest text, ghost Edit, body as the panel's focus default), `ArtifactQuickActions.tsx` (divider
before Delete), `ArtifactsMode.tsx` (Recent rows with meta and machine), `artifacts.css` (container queries, overlay
menus and tooltips, ghost and primary buttons, inline edit, inset row ring, hover timing, checkbox ink, popover width),
the `artifacts.json` catalogs (9 locales), and three e2e specs.

### First-failing evidence

Each behaviour test was committed first (`f430a268607`) and run against the unchanged code:

| Test | Failing assertion before the fix |
|---|---|
| a narrow thread panel keeps the artifact title and reaches every action from More | title width: expected >= 48, received 0 |
| opening an artifact from the list focuses its content, not the version picker | body: expected focused, received inactive (the version picker had focus) |
| an edit conflict offers one way to open the latest version | "Open latest": expected 1, received 2 |
| the Recent list shows each artifact's version, age and machine | expected "v2 · yesterday", received "Release checklist" |
| compact sidebar keeps filters in a popover (selector corrected) | popover left: expected >= 53, received 29.8 |

All five pass after the fixes. Visual rows (L2, L5, L7-L11, L13, L14) close on before and after captures of the same
matrix cells; measured: the older-version header went from 123px to 87px (three rows to two), the Studio header at
1024 in Korean from 67px to 51px (no wrapped segments), the Studio header at 768 from 147px to 51px, and the thread
panel's title from 0px to 143px at 1024 and from truncated to 143px at 1440, with no control past the panel edge.

### Verification (head `fd201dcb48f`; the L18 commit after it reran Playwright, 44 passed, and the 768 captures)

| Check | Result |
|---|---|
| `vitest run` src/artifacts, src/ui-state, src/bot-home, palette, sidebar, components/chat, src/host | 1676 passed, 1 failed: `threadMenu.test.ts`, the known failure; this branch never touches it, and current `origin/goat2` fixes it (#5223), so it clears at the next merge of `origin/goat2` |
| `vitest run src/artifacts --project browser` | 13 passed |
| `vitest run src/v1/seam/goat2/rightPanel` (the panel focus default) | 69 passed |
| Playwright `artifacts.spec.ts`, `artifacts-lifecycle.spec.ts`, `artifacts-redesign.spec.ts` | 44 passed |
| `pnpm --filter @goat2/web typecheck`, `pnpm -r typecheck` | clean |
| `pnpm check:i18n`, `pnpm check:parity` | 0 problems, 0 findings |
| `node scripts/check-ratchets.ts`, `check-v1-graph.mjs`, `check-discipline.ts origin/goat2 HEAD` | pass, 0 problems, 0 findings |

NOT RUN: an axe pass (no in-repo axe runner; the WCAG rows above are measured or captured, not a conformance claim);
the full web unit suite beyond the listed folders; the packaged desktop app against a live host; Japanese and the other
six locales beyond one Japanese capture at 1024 and the i18n check; Windows and Linux rendering.

### What did not improve, and what would refute this direction (LOOP-PESSIMIST-01)

- The Studio still jumps 40px when a second artifact opens a tab strip; this cycle left that owner-tested behaviour alone.
- The first Code tab still flashes an empty code block while the highlighter loads.
- The filter popover fits over the sidebar at its default width only; a sidebar narrowed toward its 168px minimum still
  lets the 13rem popover reach over the rail.
- Recent now carries metadata but remains a short centred list in a large empty well.
- A hypothesis that died: the empty Markdown code block looked like a render failure; it was the shared highlighter's
  load delay (the text appears about two seconds later).
- This direction is wrong if people working at a 1024 window find star, copy and download one click deeper in More
  too often (folding starts below a 48rem viewer, which a 1024 window's Studio is), or if the thread panel's second
  row for Preview/Code/Diff reads heavier than a truncated title would. Either shows up as owner feedback on the 1024
  captures or as those actions going unused from the folded menu.
