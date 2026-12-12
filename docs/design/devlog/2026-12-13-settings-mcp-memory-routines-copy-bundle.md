# Settings, MCP, Memory, Routines and Windows copy E2E bundle (#5720 #5705 #5704 #5709 #5718 #5726 #5725 #5710)

## Goal

Eight Devin E2E findings on `goat2`, fixed in one Ready PR (`Closes` each):

- #5720: one malformed MCP server entry in `settings.json` no longer hides every server behind "No external MCP servers configured". The host reads the valid servers (they show and keep running), names the entries it cannot read, and Settings > Skills & MCP says so; a whole unreadable or newer file shows a warning instead of the empty state. Writes stay refused while any part of the file is unread, so nothing the host could not read is overwritten.
- #5705: removing an MCP server also drops its name from `mcpEagerServers` and `mcpLazyStartServers`, so a re-added server of the same name starts with the default Start on demand.
- #5704: an open Routines page refreshes a routine shown as Running until it settles, so Last run moves to Succeeded or Failed and Run now turns back on without leaving the page.
- #5709: Settings memory search (the `memory_search` UI command) includes registered external folders for an unscoped or user-scope search, as the MCP `memory_search` tool already does; project and thread filters never include them.
- #5718: memory markdown lists show bullets and numbers (including an ordered list's start number) in the read view and the Live WYSIWYG editor.
- #5726: Settings > OS Permissions no longer shows "Computer use permissions are still being checked" beside permission rows that already answered.
- #5725: the host startup recovery hint names the real control: File > Start Host on macOS; Windows and Linux, whose window hides the native menu, say to quit and reopen GOAT.
- #5710: the Projects & Git Workspace folder button names the platform file manager (Finder, File Explorer, file manager).

## Baseline & Audit Evidence

Baseline `origin/goat2` `868bcae59b7c` (2026-12-13, after #5732). Issues read in full with `gh issue view <n> -R goat-si/goat`.

- Observed: `pnpm check:ratchets` on the baseline exits 0 with `host-core-src-lines 119678 / 119810` (on `12a55f7e54` it was 119811, red, until #5732). The lane rule is a net-zero or negative change to `crates/goat2-host-core/src` production lines.
- Observed: #5705 already has open PR #5714 (head `21e2b97cd4`, same fix plus a test, Fast CI red only on the host-core ratchet above). Its two commits are carried here with their authorship.
- #5720, observed: `crates/goat2-host-kit/src/settings.rs:160-180` turns any `HostSettingsFile` parse failure into `unreadable_defaults()` plus a private `frozen` reason; `is_authoritative()` (`:61`) is false then and keeps MCP OAuth records from being retired (`crates/goat2-host-mcp/src/oauth/records.rs:28,89`). `HostFrame::Settings` (`crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs:114-136`) carries no read state; `crates/goat2-host-ws/src/ws/feeds_inbox.rs:6-26` builds it; the web renders the empty row from `settings.mcpServers` (`apps/web/src/SkillsMcpSettingsScreen.tsx:314-319`).
- #5705, observed: `crates/goat2-host-gateway/src/mcp_servers/mod.rs:822-843` removes only `mcp_servers[name]`.
- #5704, observed: `apps/web/src/settings/routines/useRoutinesController.ts:104-134` lists routines on mount and retry only; `:209-232` sets `running` after Run now and nothing refreshes it; `RoutineRowCard.tsx:270` disables Run now while `running`. No routine push frame exists.
- #5709, observed: `crates/goat2-host-memory/src/memory/commands.rs:206-266` never calls `external_search`; `crates/goat2-host-memory/src/memory/mcp.rs:217-266` merges it for unscoped or user-scope searches without project or thread filters.
- #5718, observed: `apps/web/src/settings/memory/MemoryFileView.tsx:139-148` renders `ul`/`ol` as flex columns with no list style and drops `start`; `memoryStyles.css:107-110` sets no `list-style-type`; Tailwind preflight (`apps/web/src/index.css:1`) resets lists to none.
- #5726, observed: `crates/goat2-host-core/src/core/commands/computer_use.rs:397-403` copies the `screen.app()` snapshot message into `diagnostic_reason` whenever the permission answer has none. The snapshot peeks the same probe slot (`crates/goat2-host-cua/src/cua/status.rs:315-344`); the Settings read takes the finished probe's result first (`status/bounded.rs:179-203`), so the peek starts a new check and answers `computer_use_permission_pending` (`crates/goat2-host-cua/src/cua/engine/app_engine.rs:8-9,447-456`) on every Settings read.
- #5725, observed: `apps/web/src/i18n/translations/*/app.json:23` names "GOAT > Start Host" in all 9 locales; `apps/desktop/src/window/DesktopApplicationMenu.ts:39-76` puts Start Host under File on every platform (the app-name menu has none); Windows/Linux windows use `titleBarStyle: "hidden"` (`DesktopWindowAppearance.ts:99-121`) and `autoHideMenuBar` (`main.ts:584-590`); the reporter could not reveal the menu with Alt, Alt+F or F10.
- #5710, observed: `apps/web/src/settings/ProjectsSettingsPage.tsx:320-328` always renders `settings.projects.openInFinder`; `apps/web/src/fileContextMenu.ts:101-111` already labels by the desktop's `revealKind` (`apps/web/src/state/shell.ts:106`).

## Plan (P, 2026-12-13)

Class **C4** for #5720 (persisted settings read path and an additive `HostFrame::Settings` field); the rest are C1/C2 (#5705, #5709 host; #5704, #5718, #5725, #5710 web; #5726 host-core). One work phase, one branch, ordered commits, one Ready PR to `goat2`.

Non-goals: per-entry write-back of unreadable MCP entries (writes stay refused, the existing safety rule), a routine push frame, a visible Start Host button (needs a new desktop IPC and `apps/desktop/src/preload.cts` is at the 1000-line cap), the read issue in the agent RPC settings snapshot (`crates/goat2-host-core/src/ws/remote_settings.rs`, `fetch_remote_settings`) and `goat2 mcp list`, which show the readable servers without it (follow-up), `apps/mobile`, merging.

### Decisions

- D1 (#5720) lenient MCP read in `goat2-host-kit`: after the strict parse fails, a version-1 file without duplicate keys is read again with each `settings.mcpServers` entry parsed on its own; unreadable entries are dropped from the in-memory settings and named. If the rest still reads, the store serves those settings, stays frozen (every write refused with a reason naming the entries) and `is_authoritative()` stays false. Anything else keeps today's defaults. The duplicate-key check keeps the strict reader's refusal of duplicate fields (`crates/goat2-contracts/src/settings.rs:704-706`).
- D2 (#5720) wire: `HostFrame::Settings.settingsReadIssue?: { kind: "unreadable" | "newer" | "mcp_servers", mcpServers?: string[] }`, absent when the file read whole. Open schema and an optional field: older clients ignore it; `kind` is an `open_enum!` so a newer kind reads as `Unknown` instead of refusing the frame. The value is fixed for the store's lifetime (settings.json is read once per host start). Built: it comes from a new `WsHost::settings_read_issue` (default `None`; goat2-host-core answers from its store), so both settings feeds (local and the Pen peer panel) carry it and a remote machine's frame reaches the client unchanged (the home host forwards it as raw JSON, `crates/goat2-host-ws/src/ws/remote_settings/stream.rs`). A first cut through `WsOptions` set in `crates/goat2-host/src/server.rs` was dropped: every line of `crates/goat2-host/src` counts and its ratchet has no slack.
- D3 (#5720) web: `HostClient` keeps the last read issue like `externalMcpInjectionEnabled`; Skills & MCP shows a warning row naming the unreadable entries, or the unreadable/newer file, and never the empty-server row while the file is unread.
- D4 (#5705): cherry-pick #5714's two commits (authorship kept).
- D5 (#5704): while any listed routine is `running`, the controller lists routines again every 5 s, one request at a time, inside the existing load effect (the `react-effect-hooks-justified` count is frozen) gated by a `useLatestRef`; a mutation generation that moves at the start and end of every create/update/toggle/run/delete drops any refresh that was out across it; nothing reaches an unmounted page. No `try/finally` (React Compiler bails out on it).
- D6 (#5709): one helper in `goat2-host-memory` merges external hits for both the UI command and the MCP tool (same reservation and `incomplete` rule).
- D7 (#5718): lists use class rules in `memoryStyles.css` shared by the read view and the editor canvas (disc/circle/square, decimal, task items without markers); the read view keeps `start` and stops using flex.
- D8 (#5726): the merge skips a `computer_use_permission_pending` snapshot (`AppAvailabilityDiagnostic::settings_diagnostic` in goat2-host-screen); a pending Settings probe already carries its own diagnostic (`crates/goat2-host-cua/src/cua/status/answer.rs:210`), so pending/pending is unchanged. host-core: the block is 3 lines shorter and `WsHost::settings_read_issue` adds 3: 119678 before and after.
- D9 (#5725): `app.hostStartMenuHint` becomes "Use {menu} in the menu bar" with `{menu}` built from `desktop.file` › `desktop.startHost` (the native menu's own strings), and a new `app.hostStartRelaunchHint` ("Quit GOAT and open it again") serves Windows and Linux; 9 locales. Relaunch is the conservative step the reporter verified; that Linux cannot reveal the menu is not proven, only that its window hides the menu bar like Windows.
- D10 (#5710): the label follows the desktop bridge's `platform` (`darwin` Finder, `win32` File Explorer, else File Manager), synchronous, with new keys; 9 locales.

### Verification

Red then green: host-kit settings tests (malformed entry, duplicate keys, newer, unreadable), gateway removal test (#5714), memory command external search test (plus project and thread negatives), host-core permissions test with a pending snapshot, ws settings frame test, web tests for Skills & MCP warning, routines polling (fake timers), memory list styles in Chromium, start-host hint per platform, Projects reveal label per platform. Then `cargo test` on touched crates, `cargo clippy -D warnings`, `cargo fmt --all --check`, `pnpm -r typecheck`, touched web unit and browser tests, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2`, `pnpm check:parity`.


## A-gate (gpt-6.1-terra xhigh, 2026-12-13): FAIL, one P1, folded

- P1 (D1 opened an OAuth retirement hole: partial recovery exposed servers while `is_authoritative()` stayed false, so a retargeted server's old record could be replaced unrevoked by a new sign-in). Folded: `SettingsStore::unknown_mcp_servers`/`knows_mcp_server`; `retire_stale_locked` asks per server and `reconcile_records` counts unreadable names as configured, so known servers are still signed out and unreadable entries keep their records (`crates/goat2-host-mcp/src/oauth/records.rs`). Regression `an_unreadable_mcp_entry_keeps_its_record_and_the_other_servers_are_still_reconciled`.
- P2 wiring (both feeds, remote view): folded through `WsHost::settings_read_issue` (see D2); tested over the real router (`crates/goat2-host-ws/tests/wire_budget/boot_shell.rs`). The peer panel feed shares the same call; not tested on its own.
- P2 task-list classes and `start`: folded (className and start forwarded; Chromium test covers ordered start, nested bullets and task items; the editor codec has no task items, so the editor test covers numbers and bullets).
- Other notes folded: routines single in-flight + mutation generation (D5) with reverse-order, deletion and unmount tests; memory merge after both branches with project/thread/project-scope negatives and the limit; duplicate keys refused at any depth before a JSON value is built; D9 Linux wording; contract compatibility test (absent, known, unknown kind, null refused).

## Proofs (B/C, 2026-12-13, observed)

Red before the fix, green after, on this branch:

- #5709 `cargo test -p goat2-host-memory --lib ui_commands_search_includes_external`: red, the Settings search returned only `concepts/disposition.md`; green with the external hit.
- #5720 host-kit: base `settings.rs` with a reduced test (old API only) gives `left: []` for one bad entry; green 7/7 settings tests. OAuth: base `records.rs` over the new partial read gives `reconcile_records` 0 (`left: 0, right: 1`); green 13/13 records tests. Web: `skillsMcpSettings.test.tsx` #5720 case red (no notice), green 10/10.
- #5704 `useRoutinesController.test.tsx`: 3/3 red (no refresh), green; routines suites 38/38.
- #5718 `MemoryLists.browser.test.tsx` (Chromium, Tailwind preflight loaded; a control asserts a bare list computes `none`): base gives editor `none` and read view `start` null; green 3/3.
- #5725 `hostStartRecoveryHint.test.tsx` and #5710 `ProjectsSettingsPage.test.tsx`: red, then green.
- #5726: `the_settings_diagnostic_never_repeats_a_pending_permission_check` (goat2-host-screen) and the host-level `os_permissions_never_repeat_a_pending_snapshot_and_keep_other_app_diagnostics` pass. The host-level test cannot fail on base on macOS or headless Linux: the permission answer there carries its own diagnostic (macOS test binary outside an app bundle; Linux "Foreground-only input on X11 ... /dev/uinput" even under xvfb-run + dbus-run-session on the Linux lane machine), so the merge is not reached. It reaches the merge where the answer is silent (a Windows test binary, the packaged macOS app of the report).

NOT RUN: a host-level fail-before reproduction of #5726 (no test platform available here gives a silent permission answer; Windows unit tests are opt-in CI).
NOT RUN: packaged-app reproduction of any of the eight issues (no Dev app build in this lane).

## C-gate round 1 (2026-12-13, head 9449a88f20)

- claude-opus-5-5 xhigh: PASS, five P3. Folded: server row writes (enable switch, Edit, Remove, Start on demand) are off while a read issue stands, and "All environments" shows no single machine's read issue; devlog non-goal reworded (the agent RPC snapshot and CLI, not the remote view); stray blank lines. Kept: `SettingsStore::is_authoritative` (tests read it; its doc says what it means). Not run: the Windows lane that would make the #5726 host-level test reach the merge (Fast CI only in this lane).
- xai/grok-4.7 xhigh: PASS, one P3 folded: Agent tools, built-in skill and global skill switches are off too while a read issue stands (the host refuses those writes as well).
- Both reviewers: 0 P0/P1, so no second round.

## Full checks (2026-12-13, final head)

- `cargo test` goat2-contracts, -host-kit, -host-mcp, -host-gateway, -host-memory, -host-screen, -host-ports, -host-ws: every binary passes except `screen::upload_guard::tests::resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling`; `cargo test -p goat2-host-core --lib`: 811 pass, 3 `worktree::host_tests::removal_tests` fail. Both fail the same way on the exact base `868bcae59b` on this Mac (the upload test; 5 removal tests on that run), so they are not from this change.
- `cargo clippy` (the nine touched crates, `--all-targets -D warnings`), `cargo fmt --all --check`, `cargo check -p goat2-host --all-targets`: clean.
- `pnpm -r typecheck`, `pnpm check:i18n` (9 languages, 0 missing), `node scripts/check-ratchets.ts` (host-core 119678 = base, goat2-host/src unchanged), `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2`, `pnpm check:parity`, `pnpm lint:oxlint`: exit 0.
- Web: 48 unit files (373 tests), the Chromium list test, `@goat2/client` (2180 tests): pass.
