# goat2_runtime_update_install_kinds: runtime updates through each install's own channel

Owner report 2026-12-05 (Update dialog, Runtimes tab): an empty "local update for `opencodex` failed:",
"agy: command not found" on cc-01..03, Children skipped behind it without a reason, and rows shown as
"X -> X Updated".

## What the fleet updater does (crates/goat2-host-service/src/service/runtime_install.rs, fleet_updater.rs)

- **Install kind from the binary's real path**, as GOAT 1 decides it (packages/provider-core/src/server/
  maintenanceResolver.ts:380-560, maintenanceCommandPaths.ts:91-108 @ 916b5ccc1b2): npm global (updated with the
  npm of its own prefix), standalone Codex (`codex update` with the CODEX_HOME that owns it), native claude/agy/
  opencode self-updates, OpenCodex packages (below). OpenCodex Desktop (its own `opencodex-desktop` row), GOAT 1's
  managed OpenCodex, Homebrew/mise/Volta/Nix/bun/pnpm CLIs, app-bundled CLIs and GOAT's managed Antigravity ACP
  runtime are shown with who updates them and never run.
- **PATH**: the serving host records its login-shell PATH and its provider probes' binaries in
  `<data dir>/runtime-locations`; every probe and update, here and over SSH, runs with that PATH and absolute paths.
  A remote host without the record shows its rows but offers nothing until its GOAT is updated.
- **Honest results**: failures carry the exit code and redacted output; Updated only when the version moved;
  apply re-probes and refuses a changed install or OpenCodex role; an unknown role fails closed; a Home that was
  not updated holds its Children with a named reason; installers are never killed.

## OpenCodex (follow-up goat2_runtime_update_ocx_pinned)

OpenCodex >= 2.97.0 (contract `update.orchestrated/1`) installed with npm, pnpm or bun is updated with one pinned
command through its own launcher. GOAT first runs OpenCodex's read-only `ocx update --plan --json --version <v>` on
the install's machine and proceeds only when it reports nothing in flight and `canApply`; the update is then
`ocx update --yes --json --version <v> --expect-plan <token>`. Exit codes 10/11/12/64 are reported as what they mean.
Older OpenCodex says "update OpenCodex manually once".

**Deliberate difference from GOAT 1** (coordinator decision 2026-12-05): GOAT 1 keeps its own persisted
update-window state and holds uncertain updates (apps/server/src/hub/OpenCodexManagedUpdate.ts:115-151). GOAT 2
keeps no hold of its own: after an unverified update (exit 12) it re-plans and proceeds only when OpenCodex's own
plan says nothing is in flight. OpenCodex owns that state on the install's machine (its on-disk update mutex,
ownership lease and marker, sync-update-mutex.mjs isUpdateInFlight, errors counted as in flight), so it holds across
GOAT restarts and for every controller; a second GOAT-side hold could only drift from it.
