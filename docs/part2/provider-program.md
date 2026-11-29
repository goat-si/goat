# P2-U: one provider program, same as the terminal, with GOAT 1's updater

Spec: private PRD `part2/providers.md` section P9 (decision 2026-11-29), Paper P9 `3262-3`. v1 reference: `goat-si/goat` at `916b5ccc1b2`.
Lane branch `goat2_provider_program`. This page is the lane's roadmap and design; each slice below is one merge.

## Why

GOAT 2's host kept the PATH it got at start and ran an older codex (nvm 0.167.0) than the terminal (Vite+ 0.172.0).
Codex 0.171 and older do not emit item events for MCP tools called inside code-mode exec cells, so tool calls never
rendered. GOAT must run the provider CLI the person's terminal runs, follow PATH changes without a restart, and update
that same install.

## Design

### Live environment (slice 1)

- **Desktop** (`apps/desktop/src/shell/DesktopShellEnvironment.ts`, lane G) keeps v1's discovery: `$SHELL -ilc`
  capture, 10 s timeout, retries after 30 s / 120 s / 600 s, cache file. New: it also re-reads the login shell when an
  app window gains focus (at most once a minute) and every 5 minutes (v1 health-check period), and after every publish
  whose shell-owned names changed it sends them to the running host (spawned or attached), and once after each
  host start/attach.
- **Wire**: `POST /env/shell` on the host, bearer UI token (same auth as `/lifecycle/*`), body
  `{"version":1,"discovered":bool,"environment":{"PATH":"...","SSH_AUTH_SOCK":null,...}}` (v1
  `DesktopShellEnvironmentSnapshot`, `packages/contracts/src/resourceTelemetry.ts:314-358`); `null` removes a name.
  Only v1's `LOGIN_SHELL_ENV_NAMES` are accepted.
- **Host**: `goat2_engine_api::HostEnv` is a handle the host creates once and passes as `Arc<HostEnv>` into every
  engine factory's options (like the attachment resolver), so the dependency is visible and tests build their own.
  Nothing is process-wide and the host never calls `std::env::set_var` (lane E review 2026-11-29). API:
  - `var_os(name)`: overlay value, else `std::env::var_os`.
  - `vars_os()`: `std::env::vars_os()` with the overlay applied (drop-in for today's direct reads).
  - `overlay()`: the pushed names (set or unset); every engine spawner applies them to its `Command` before the
    launch's own `env_set`, so an explicit `env_set` still wins.
  - `generation()` and a change subscription; the setter is used by the host's route only.
  Every engine crate's PATH and environment reads for spawning, probing and program resolution go through the handle.
  The route accepts only v1's names, caps value length and entry count, refuses any version but 1 with a fixed
  message, and never logs or stores values.
- **Re-probe** (v1 `ProviderPathRefresh.ts:12-30`): when PATH changes, the host waits for an in-flight provider
  refresh, then refreshes all providers once through the normal refresh path (same answer bound); changes meanwhile
  share one follow-up.
- **New sessions** resolve the program from the live PATH at spawn (no caching across a PATH change).
  `GOAT2_CODEX_BIN` and a configured `binaryPath` still win.

### Open threads switch on their next turn (slice 1, second merge)

- Each Codex app-server records the program it was started with: resolved path, canonical path, file identity
  (dev, inode, size, mtime) and the version from `initialize.userAgent`.
- Before a turn starts on a quiet session, the engine resolves the program again. If the identity differs, it stops
  that app-server (as the idle stop does) and opens a new one with `thread/resume`, then starts the turn there. A
  running turn is never interrupted.
- The host lists running app-servers per provider instance: `runningPrograms: [{path, version, threads, idleThreads,
  current}]` on the provider entry. The UI says "N threads still run vX · Restart them"; `restart_provider_sessions
  {instanceId}` stops the idle ones whose program is not current (busy ones switch after their turn).

### Program info (slice 2)

New `program` on `ProviderProbeResult` (lane C contract, additive):

```
program?: {
  path: string                 // the PATH match (what `command -v` prints), or the configured path
  realPath?: string            // symlinks resolved
  version?: string
  source: "path" | "configured" | "env"   // env = GOAT2_CODEX_BIN
  install?: { tool: InstallTool, label: string, updateCommand?: string, canUpdate: boolean }
  others: Array<{ path: string, realPath?: string, version?: string, origin: "path" | "chatgptApp" | "codexPackages" }>
}
```

- Install tool classes from v1 `packages/provider-core/src/server/maintenanceResolver.ts:345-629` and
  `maintenanceCommandPaths.ts:91-108`: vite-plus, npm, pnpm, bun, yarn, volta, homebrew (formula/cask), codex
  standalone (`<CODEX_HOME>/packages/standalone/`, `CodexDriver.ts:78-110`), Claude native (`ClaudeMaintenance.ts:27-44`),
  opencode, macports/nix/mise/unknown = manual (command shown, no button).
- Other installs: every later PATH match (like `which -a`), `/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex`
  and `~/.codex/packages/*/releases/*/bin/codex`, deduplicated by real path (the standalone `current` link is the PATH match itself). Shown, never used; "Change" sets `binaryPath`.
- Versions of other installs: `<bin> --version` with a 5 s cap, cached by file identity.

### Updater (slice 3)

Port of v1 Maintenance for codex, claude, opencode (`providerMaintenanceRunner.ts:402-702`,
`providerMaintenanceCommandCoordinator.ts`, `ProviderInstallationGate.ts`, `ProviderLatestVersions.ts`,
`maintenanceNpm.ts:39-134`, `CodexDriver.ts:112-135`).

- Latest version: npm registry `<pkg>/latest` (4 s), codex standalone from `releases.openai.com/codex/channels/latest`;
  cache 1 h found / 1 min missing, in-flight deduped; looked up on each provider refresh (5 min) only when
  "Provider update checks" is on (`HostSettings.providerUpdateChecks`, default true; an older build that rewrites
  settings.json drops the field, which then reads as the default).
- Contract (v1 `packages/contracts/src/server.ts:214-250`): `versionAdvisory` and `updateState` on the provider
  entry; command `update_provider {instanceId}`.
- Run: per-install lock (in-process + lock file `<dataDir>/locks/provider-update-<sha>.lock`), re-resolve the install
  tool right before, gate new session opens of every instance sharing the install while it runs, no timeout, no
  sudo (a running update can always be cancelled, which kills its process group and releases the gate), last output line once a second as progress, then re-probe; `succeeded` / `unchanged` / `failed` with v1's copy.
- Minimum versions: v1 `model-manifest.json:4-14` compatibility rules (Codex >=0.156 supported, broken refused);
  remote manifest URL repointed to the GOAT repository.

### UI (slice 4)

Settings > Providers > detail, Program section exactly as Paper P9 `3262-3` (exported with `get_jsx` through the
in-page Paper API): path (mono), version, "the same codex your terminal runs", install tool, Change; Update line
(Update now; manual command + Copy); open-threads line; Other installs (dimmed, "not used"). Same section for Claude
and other CLI providers. Toggle "Provider update checks" in Settings.

## Ownership

| Area | Owner (reviews) |
|---|---|
| `apps/desktop` | lane G |
| `crates/goat2-host`, `crates/goat2-engine-api` | lane E |
| `crates/goat2-contracts`, `packages/contracts-rs` | lane C (via P3-C) |
| `crates/goat2-engine-codex` | lane B |
| `crates/goat2-engine-acp` (Antigravity resolution moves to the `HostEnv` handle per probe/session) | P2-B |
| `apps/web` | lane F |

## Verification (end to end, GOAT 2 (Dev) on mac-studio)

Install a second codex earlier on PATH than the terminal's, then later; GOAT follows the terminal without a restart
(probe path/version, new thread uses it, an open thread switches on its next turn); Update now updates the install
GOAT runs, and the terminal's `codex --version` changes with it.
