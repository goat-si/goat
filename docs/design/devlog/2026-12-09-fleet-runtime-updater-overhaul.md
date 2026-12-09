# Fleet runtime and Desktop updater overhaul (#4746-#4751, OpenCodex --desktop)

Base: origin/goat2 @ e27d98f889. Class: C4 (host RPC/peer RPC contract fields, process spawning, update paths).
Status: see the end of this entry.

## Units

### U1 #4746 npm prefix without <prefix>/bin/npm, explicit --prefix always
- probe_script (runtime_install.rs): for a real path under `<pre>/lib/node_modules/` also report the PATH npm
  (`command -v npm`, resolved) and whether `<pre>/lib/node_modules` and `<pre>/bin` are writable. NPM line grows
  two fields (path_npm, writable); parse_probe keeps reading the old 5-field line.
- npm_kind: `<pre>/bin/npm` present -> NpmGlobal with that npm even when `npm prefix -g` reports another prefix
  (a user ~/.npmrc prefix= is exactly that case; the update passes `--prefix <pre>` so npm writes into the
  prefix the PATH-first binary lives in). `<pre>/bin/npm` missing -> PATH npm with `--prefix <pre>` when the
  prefix is writable; refused with the reason otherwise.
- InstallKind::NpmGlobal gains `npm: String` (the npm binary to run). update_command already passes
  `--prefix`; label names which npm. Post-update verification already re-reads the PATH-first `--version` and
  fails when it did not move (live_backend_ops.rs apply_runtime_update); it keeps doing so.

### U2 #4747 Bun global installs
- probe: a candidate whose command sits in `<root>/bin/` with `<root>` = `$BUN_INSTALL` or `$HOME/.bun` emits
  `BUN\t<cmd>\t<root>\t<bun>` (bun = `<root>/bin/bun` else PATH bun, resolved).
- classify: real path in `<root>/install/global/node_modules/<pkg>/` (standard) or any
  `.../node_modules/<pkg>/` reached from a `<root>/bin/<tool>` symlink (legacy `../../node_modules`) with
  <pkg> = the runtime's npm package -> InstallKind::BunGlobal { root, bun, package, legacy_link }.
  OpenCodex keeps its own OpenCodexPackage{installer:"bun"} path.
- update: `BUN_INSTALL=<root> <bun> add -g <pkg>@latest` (GOAT 1 maintenanceResolver.ts:462-474 uses @latest:
  bun refuses exact pins inside minimumReleaseAge). Legacy layout: the stale `<root>/bin/<tool>` link (proven to
  point into node_modules/<pkg>/) is moved aside first and restored when bun fails, removed when it succeeds,
  so bun's EEXIST cannot happen. Verified by the existing post-update --version read (must change).

### U3 #4748 Claude native update through a dead loopback proxy
- After `claude update` fails, if its output names `ECONNREFUSED` against 127.0.0.1 / localhost / ::1, run one
  retry with a fresh temporary `CLAUDE_CONFIG_DIR` (mktemp -d, removed by trap) and HTTP(S)_PROXY/ALL_PROXY
  unset in that child only. ~/.claude/settings.json is never read or written by GOAT.
- When the retry fails too, the error names the loopback proxy address and says Claude Code reads
  env.HTTPS_PROXY from ~/.claude/settings.json, plus the retry's own failure.
- Windows native claude.exe: same retry via NativeUpdate env (temp dir made and removed in-process).

### U4 #4749 Cursor
- RUNTIME_PROGRAMS keeps one row per runtime, but a runtime can list program aliases: cursor -> `agent`, then
  `cursor-agent` (the provider's own lookup, install_recipes.rs:96-104). The IDE launcher `cursor` is no longer
  looked up. probe emit's version read accepts any alias name.
- installs(): a cursor candidate that is the IDE launcher (base name cursor/cursor.cmd, a path under
  `resources/app/bin/`, or --version output "No Cursor IDE installation found") yields no row.
- classify: `~/.local/share/cursor-agent/versions/...` -> native `update` (`agent update`). Cursor has no
  version feed, so the row shows its version with latest_version_no_feed and no refusal text.
- Windows: `agent.cmd`/`cursor-agent.cmd` under `%LOCALAPPDATA%\cursor-agent\` recognized as Cursor's own
  install (refusal-free, no feed); the IDE `resources\app\bin\cursor.cmd` never becomes a row.

### U5 #4750 Force update now
- Contracts (additive): ClientFrame::FleetUpdateApply `force?: bool`; PeerRpcBody::FleetUpdateApply
  `force` (serde default false); FleetApplyItemResult `busyThreads?: u32` set when an item was skipped
  because threads were working (or activity unknown -> busyThreads absent, reason text says so).
- FleetUpdater: user applies (`apply`, `member_apply`) check each target's activity first through a new
  `ActivityReader` (host-core: this host's busy_threads, Pen members' live host status like
  auto_update.rs machine_busy). Busy or unknown -> item Skipped with the reason; `force: true` skips the check.
  Automatic rounds (apply_expecting) keep their own gate unchanged.
- Server restart: the detached updater gets `--interrupt-running` when forced so restart_unmanaged does not
  refuse on busy threads (default unchanged).
- UI (apps/web UpdateEverythingDialog/Rows): rows skipped as busy show "Waiting: N threads working"; each such
  machine header gets "Force update now", and the dialog a fleet-wide "Force update now" for all busy-skipped
  rows. Both open a confirmation: active turns on those machines may be interrupted. Client body gains force.
  Fake host mirrors it.

### U6 #4751 Renamed package migration
- classify: pi whose real path is `<prefix>/lib/node_modules/@mariozechner/pi-coding-agent/` with an npm that
  can write the prefix (same rules as U1) -> InstallKind::NpmMigrate { prefix, npm, from, to }.
- update: `npm uninstall -g --prefix P from`, then the same npm installs `to@<v>` globally with `--prefix P`;
  when that install fails the old package is reinstalled at its previous version and the step fails with both
  outcomes. Post verify as U1.
- Contract: FleetRuntimeUpdateEntry `migrateFrom?: string` so the row reads "Migrate & update" and names the
  old -> new package.

### U7 OpenCodex Desktop headless and Windows hardening
- Desktop rows (InstallKind::OpenCodexDesktop) with an ocx command: the check runs
  `<ocx> update --desktop --check --json` (bounded). A result with schema `ocx.desktop.headless-update/1` and
  exit 0 makes the row updatable (OpenCodex 2.100.4+, Windows MSI installs today); anything else keeps
  DESKTOP_MANAGED. Apply runs `<ocx> update --desktop --json` and reads outcome/exit code (0 done; 1
  unchanged; 2 old runtime serving; 3 uncertain), then re-reads the version.
- Windows: the Windows probe also finds `ocx.exe` beside `opencodex-desktop.exe` and classifies it Desktop
  (today every Windows OpenCodex is refused with OPENCODEX_WINDOWS); the headless update runs as a native
  program (no shell). Audit Windows update paths: .cmd/.exe resolution, error text from stdout when stderr is
  empty.

## Verification
- Red-first unit tests per unit in runtime_install_tests.rs / runtime_install_windows_tests.rs /
  fleet_updater tests / live backend fixture tests with fake binaries (scratch dirs, no live data dir).
- Web: vitest for the force flow (--maxWorkers=2), typecheck, contracts regenerated
  (GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated).
- Gates: v1-lift --check, pnpm check:ratchets, check-discipline, cargo fmt --check, clippy -D warnings.


## Status (2026-12-09)

P/A/B done; C in progress. Plan audit (Codex gpt-6.1-terra xhigh) P1s folded in: the local apply holds
admission (`ActivityReader::hold_local`) and members fence themselves; Bun ownership needs the literal
`../../node_modules/<pkg>/` link or `<root>/install/global/node_modules/<pkg>/` plus a matching package.json name;
Claude's retry claims only what the output shows (a refused loopback proxy) and names settings.json as where to
look; OpenCodex headless Desktop reads exit 2 (old runtime still serving) as a refusal with OpenCodex's words.

C-gate review r1 (same model) P1s and their fixes:

- Hold lifetime: the admission hold now outlives the apply until `FleetBackend::local_updates_settled` (no
  local update command still running, no server updater claim; bounded by `UPDATER_DEADLINE`).
- Server restart after the reply: covered by the same hold (admission stays closed until the updater ends).
- Older Pen members: new capability `fleet.update_idle_gate/1`; an unforced apply to a member without it waits
  as `activity_unknown` (`MemberApply::Waiting`), and `force` is sent only to members that read it (older ones
  reject unknown `PeerRpcBody` fields).

Decisions: unknown activity (SSH-only machines) counts as busy, so their rows wait and need Force update now
(fail closed, as automatic updates do). Automatic rounds keep their own gate (`Gate::Automatic`). OpenCodex's
headless Desktop updater exists only for Windows MSI installs (OpenCodex 2.100.4+); macOS/Linux Desktop shims
answer usage (exit 64) and stay `Managed by OpenCodex Desktop`. Cursor's latest release is read from
https://cursor.com/install (`downloads.cursor.com/lab/<version>/`). An agent/control tool for fleet updates
(#4750 item 3) is not part of this change; the host RPC carries `force` for any client.

Machine note: macbookair's CommandLineTools ld cannot read the MacOSX27 SDK (`unknown architecture
arm64e.x1`); builds here set `SDKROOT=.../MacOSX26.5.sdk` per command.

Not covered (GOAT 1 parity gap, pre-existing): pnpm, Yarn and Volta global updates (GOAT 1
maintenanceResolver.ts:476-560) stay manual in GOAT 2.

C-gate review r2 (final round) P1s and their fixes:

- A cancelled apply: the holds now live in `SettlingHolds`, whose drop (return or cancellation) hands them to the
  watcher; `a_cancelled_apply_keeps_admission_closed_until_its_updates_end` covers it.
- Automatic rounds: their admission hold goes through `FleetUpdater::settling_hold` too, so it outlives an
  installer GOAT stopped waiting for.
- Deadlines: the server updater claim keeps its own `UPDATER_DEADLINE`; an installer still running holds
  admission up to `INSTALLER_HOLD_MAX` (2 h, then a warning). Unbounded would let one hung update command keep
  the machine from starting any run until GOAT restarts; that tradeoff is deliberate.
