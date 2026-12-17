# Windows window placement, updates, files and readiness

Audited against `a0d476596ef50186d79963bd7f90872180c70ca5`. This change keeps the current install recovery protocol, host file authorization and computer-use grant policy.

## What failed and what changed

- `apps/desktop/src/window/mainWindowPlacement.ts:133` returned a 780-high window for a 680-high work area. `apps/desktop/src/window/attachMainWindow.ts:14` included the taskbar. Fit the first window and recovered bounds to the available area and cap the native minimum at the fitted size. Larger screens keep the default. GOAT 1 at `916b5ccc1b2`, `apps/desktop/src/window/mainWindowPlacement.ts:145`, also returns the default unconditionally on first launch.
- `apps/desktop/src/updates/windowsHelperScript.ts:432` intentionally accepts a missing registered backup after interrupted adoption. See `scripts/release/windows-nsis-script.ts:329`. The confirmed failure was earlier at `apps/desktop/src/updates/windowsUpdateInstaller.ts:110`. A regular file at either swap destination was reported missing and the helper started. Only an absent entry is free. Occupied files and links stop handoff before quit.
- `apps/web/src/desktop/useDesktopBridges.ts:206` returned no match for a drive path differing only in case and separators. Reuse the workspace path comparison after traversal validation and retain the filename spelling.
- For #6025, `packages/shared/src/markdownWindowsPaths.ts:11` already protected absolute drive paths. The two chat pipelines lost a separator before an underscore in relative image paths. Normalize local image separators before escape decoding and reject parent segments there. GOAT 1 at `916b5ccc1b2`, `apps/web/src/components/ChatMarkdown.tsx:1270`, only replaces separators on the preserved local source. In GOAT 2, pass known file failure tags through the asset cache to the existing translated fallback. Retry replaces stale details and clears them on success.
- For #4090, Windows runs through `crates/goat2-host-cua/src/cua/status.rs:277` and `crates/goat2-host-cua/src/cua/engine/app_engine.rs:516`. The first Windows blocker lost its recovery instruction in the engine. A cancelled probe task with otherwise ready grants also returned Ready. Keep the first actionable blocker, leave advisories nonblocking and report unavailable when Windows preflight fails.

## Local evidence

The new cases failed before repair. The desktop window and update tests plus `scripts/release/windows-nsis-update.test.ts` passed 94 tests. The web bridge and media suites passed 53, shared Markdown suites passed 69 and client media paths passed 4. `cargo test -p goat2-host-cua` passed 990 with seven existing live-device tests ignored. Light and dark chat captures with a simulated host show separate missing and restricted file messages and retry controls.

NOT RUN: Native Windows install, taskbar and live driver tests. These checks use simulated displays, filesystem fixtures and synthetic preflight inputs. The historical restart timeout in #4090 remains unverified.
