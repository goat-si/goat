# goat2-host

The GOAT 2 engine host (lane E). One Rust process started by Electron main (lane G) that ties
`goat2-contracts`, `goat2-thread-store` (lane A) and the engine drivers (through
`goat2-engine-api`) together. Most modules below live in a `goat2-host-*` crate
(`docs/structure/41_host_crates.md`); this crate is the composition root and re-exports them under these paths.

Design sources: PRD Part 1 (`prd-src/part1/{runtime,storage,model,mcp}.md`),
`docs/structure/` on `goat2`, `docs/lanes/PART1.md`. v1 ports are listed in `docs/PROVENANCE.md`.

## Modules

| Module | What |
|---|---|
| `api` | Internal seam: `McpHost` and `WsHost` traits the transports call, UI commands (contract `ClientFrame`) with v1 `AgentSurfaceError` reasons, the v1 result envelope |
| `store` | `ThreadStore` seam implemented over lane A's `goat2_thread_store::Store` (`LaneAStore`) |
| `engine` | Re-exports `goat2-engine-api`; `fake` scripted engine; `codex`: lane B's `CodexEngineFactory` (capabilities from the driver, program from `GOAT2_CODEX_BIN` else `codex` on PATH) with the attachment resolver: only `blobs/<name>` in the thread folder, image bytes read through `O_NOFOLLOW` descriptors; `claude`: lane P2-A's `ClaudeEngineFactory`, registered as `claudeAgent` beside `codex` (program from `GOAT2_CLAUDE_BIN` else `claude` on PATH; `CLAUDE_CONFIG_DIR=<dataDir>/claude-home`, mode 0700, set over the inherited value so GOAT 2 never uses the person's `~/.claude`; attachments are saved `blobs/<name>` paths only); `sdk`: the `pi`, `omo`, `mhc`, `muse` and `opencode` factories; `acp`: lane P2-B's `AcpEngineFactory` registered as `grok`, `fx`, `antigravity` and `aside` (`aside-acp` from `GOAT2_ASIDE_ACP_BIN`, else beside `goat2-host` or on PATH) (programs from `GOAT2_GROK_BIN` / `GOAT2_FX_BIN` else `grok` / `fx` on PATH; Antigravity from `GOAT2_ANTIGRAVITY_BIN` else its ACP runtime, then `agy`, on PATH, signed in through GOAT 2's own profile `<dataDir>/providers/antigravity/<sha256>`, mode 0700, never `~/.gemini`; a second instance's profile lives in its provider home), each with the attachment resolver and GOAT's stdio MCP bridge `goat2-acp-mcp-bridge` (beside the `goat2-host` executable, or `GOAT2_ACP_MCP_BRIDGE`); `RegistrySource`: the ACP registry catalog (`<dataDir>/caches`, `tools`, v1's CDN index over HTTPS), v1's runtime coordinator (a registry probe's URL sign-in waits there for consent, shown as the row's `auth.action`) and one factory per agent id for `acpRegistry` instances (`acpAgentId`): probes inspect and never install, sessions install what is missing; it answers `search_acp_registry`, `prepare_acp_registry_agent` and `accept_acp_registry_url_auth` (a probe's sign-in, or a session's open `signin` request) |
| `core` | Per-thread actor (mailbox + lane), scheduler (runs admitted by host pressure with no fixed cap unless `GOAT2_MAX_RUNS` sets one, 2 starts, parked waits), follow-up modes, Stop hold, wait/async children, child wake, restart wake, memory policy, commands with clientRequestId dedupe, MCP effects |
| `mcp` | `rmcp` streamable HTTP at `/mcp`: `goat_describe` + `goat_call` over the paths in the `goat2-host-mcp-catalog` registry, per-thread tokens |
| `ws` | WebSocket at `/ws`: `subscribe_cards`, `subscribe_thread` (replay, caught up, resets, text appends), pages, commands |
| `stall` | Stall recorder: `<dataDir>/logs/stalls.ndjson` (event loop and actor handlers) |
| `server` | One 127.0.0.1 axum server: `/ws`, `/mcp`, `/health`; `host.json`; generation; ready line |

## One server per machine (lane R-L, PRD /lifecycle)

- `goat2-host` (the app starts it; owner `app`, exits when stdin closes), `goat2-host serve`
  (headless or service; owner `service`, stdin ignored), `goat2-host status` (exit 0 only when
  the `host.json` server answers as itself), `goat2-host version`.
- `goat2-host connect [--data-dir D] [--json]` reports the local host's attachment URL and
  identity after checking `/health`. It exits 1 when no host answers and never prints the token;
  clients read the token from the private `host.json` file.
- `goat2-host update --archive FILE [--sha256 HEX] [--signature FILE] [--public-key FILE] [--prefix DIR] [--data-dir D] [--yes | --stage-only]`
  verifies an Ed25519 release signature in-process (over `SHA256SUMS` / `SHA256SUMS.sig` or the
  copied archive) against the trusted public key (`--public-key`, `GOAT2_RELEASE_PUBLIC_KEY_PATH`,
  or `GOAT2_RELEASE_PUBLIC_KEY`) and verifies the `.tar.gz` or `.zip` SHA-256 and extracted binary
  digest BEFORE executing the staged binary's `version` check. It then stages its version and
  switches installer-owned launchers after any service update succeeds.
  Builds that carry the ML-DSA-65 release key (`crates/goat2-host-service/src/update/pq.rs`) also
  check `SHA256SUMS.mldsa65.sig` (or `--mldsa65-signature FILE` with `--archive`) over the same
  `SHA256SUMS`: a signature that is there must verify. `--mldsa65-policy prefer|require` (or
  `GOAT2_RELEASE_MLDSA65_POLICY`) decides a missing one: `prefer` (nightly and local default)
  accepts Ed25519 alone, `require` (always on stable) refuses. Stable refuses `prefer`, and
  `require` without a built-in key refuses to update. `--mldsa65-public-key FILE` (or
  `GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH`) works only on local builds.
  Pass `--stage-only` (mutually exclusive with `--yes`) to download, verify, and publish into
  `<prefix>/versions/<version>` without switching launchers or restarting any running service.
  After an update, the release archive stays in `<prefix>/delta-base/<version>/` (one version). When the
  next release publishes a signed `delta-manifest-<os>-<arch>.json` with a patch for it, only the patch is
  downloaded, and the rebuilt archive must have the digest `SHA256SUMS` lists. A missing or damaged piece
  falls back to the full archive. A signature, policy, URL or symlink problem stops the update.
  `--no-delta` (or `GOAT2_UPDATE_DISABLE_DELTA=1`) always downloads the full archive and keeps none.
  Alternatively use `--base-url URL`
  (or `GOAT2_RELEASE_BASE_URL`) and `--version VERSION` (default `latest`); no URL is built in.
  Remote release URLs must use `https://` (enforcing HTTPS-only redirects up to 3 hops);
  cleartext `http://` is permitted only for loopback hosts (`127.0.0.1`, `::1`, `localhost`) for
  local tests with redirects disabled (`--max-redirs 0`).
  A running installed service remains on its old version unless an interactive confirmation or
  `--yes` approves a restart. The command reports when a service restart and launcher switch remain pending.
- `goat2-host service install [--no-start] [--data-dir D] [--allow-dev-binary]` and
  `goat2-host service status|restart|uninstall [--data-dir D]` manage a systemd user unit on
  Linux, a launchd user agent on macOS, or an interactive Task Scheduler task on Windows.
  Linux requires a user manager and lingering; uninstall leaves the data directory intact on every OS.
  On macOS, the plist lives in `~/Library/LaunchAgents`; `--no-start` writes it without
  loading it, and `restart` can load it later.
  A development binary in a temporary or Cargo target directory requires `--allow-dev-binary`.
  The `goat2` alias accepts the same arguments. Windows tasks use a per-data-directory name
  under `\GOAT 2\`, start at user logon, and run with the user's interactive token. `--no-start`
  registers the task without starting it; status verifies its EnginePID against the answering host.
  Service changes refuse a task whose definition does not match the expected ownership markers.
  Linux service status includes `enabled`, `linger`, and `problems` for a stopped or disabled unit,
  an unavailable user manager, and disabled or unavailable lingering.
  The service reads `<data-dir>/service.env` at every start: `KEY=VALUE` entries accept quotes
  and comments and are literal, with no shell expansion. `PATH`, `HOME`, `GOAT_HOME`,
  `GOAT_BOOT_SERVICE_UNIT`, `GOAT_SERVICE_LAUNCHER_CONTEXT`, `GOAT2_HOST_OWNER`,
  `GOAT2_SERVICE_UNIT`, `GOAT2_APP_OWNER_ID`, `GOAT2_SHELL_ENV`, `GOAT2_DATA_DIR`, and `GOAT2_HOME` are
  protected (case-insensitive); settings such as `GOAT2_HOST_PORT` and `GOAT2_CODEX_BIN` may be set. Missing files are ignored; other read errors stop startup.
  A service invocation can pass `serve --service-unit <name>` to identify its unit before
  `service.env` is read; the Windows task uses this flag.
  Service commands serialize on a unit lock; Linux and macOS use atomic rename operations to detect a
  unit replaced at the final file-operation boundary. Exact S4b-format units remain usable and
  migrate to the current format on reinstall. Loaded output modes are verified through systemd;
  configured log paths are checked in the exact locked unit file. Systemd 255 does not expose
  the loaded append paths independently.
- The store lock refuses a second host for the same data dir before it signals or writes
  anything; `goat2-host` then exits 75 and the app attaches to the running one.
- 127.0.0.1 clients always reach this host (GOAT v1's 127.0.0.1 vs *:PORT takeover). Unix: the host
  binds (never listens on) 0.0.0.0, [::] and [::1] at its port, then listens on 127.0.0.1, so no
  other server can listen on the loopback or wildcard address there. Windows: the 127.0.0.1
  listener is SO_EXCLUSIVEADDRUSE; a later wildcard bind can coexist but never gets loopback clients.
- `host.json` (0600) = pid, pgid, port, generation, token (per server start), instance (random per
  start), owner, version, engine groups. `/health` answers `{ok, generation, pid, instance, owner,
  version}` so a client checks it reached that server.
- Quit (PRD /lifecycle "앱을 끌 때"): `GET /lifecycle` (UI token) answers `{busyThreads, detached}`;
  `POST /lifecycle/detach` keeps the host running without the app (stdin EOF ignored, `host.json`
  owner becomes `service` and `ownerId` stays, so the next app attaches, and only the app that started
  it may replace it, with the explicit idle stop below); `POST /lifecycle/stop`
  shuts it down. `POST /lifecycle/stop-if-owned` is the app ending the host it started: refused (409) once
  detached, while detach is refused once stopping (one lock decides). `goat2-host stop` verifies the
  recorded server and sends the stop on the same connection, then waits for its process to exit.
- `goat2 host restart [--force]` (#7237) stops the data dir's host and waits until another start of it answers. Without
  `--force` the host decides idle under its admission fence (`POST /lifecycle/stop-if-idle` with `x-goat-explicit-stop: 1`) and
  a busy one keeps running. The app or the service manager that runs the host starts the next one, otherwise this command
  does (`goat2_host_service::host_restart`). It never signals a process. On Windows, keep the console open until it answers: when
  this command is the one that starts the next host, Ctrl+C or closing the console in between leaves none running.

## Launch contract (lane G)

Env `GOAT2_DATA_DIR`, `GOAT2_HOST_PORT` (0 = free port; Dev app uses 3873), `GOAT2_HOST_TOKEN`
(absent: generated per server start), `GOAT2_HOST_OWNER` (`app` | `service`). The token is always
written to `host.json`, mode 0600. Ready = one JSON line on stdout
`{wsUrl, mcpUrl, port, generation}` and `/health` returns 200. The host runs as its own process
group, exits when stdin closes (not under `serve`), and kills process groups a previous host left in
`host.json`. `GOAT2_BUILD_COMMIT` at build time stamps the version.
`GOAT2_ENGINE=fake` uses the scripted fake engine. `GOAT2_CLAUDE_BIN` overrides the Claude Code program. `GOAT2_GROK_BIN`,
`GOAT2_FX_BIN` and `GOAT2_ANTIGRAVITY_BIN` override the Grok, fx and Antigravity programs (the Antigravity one is the
`agy` CLI or a runtime with `localharness_external` beside it). `GOAT2_ACP_MCP_BRIDGE` overrides where ACP agents find
GOAT's stdio MCP bridge (default: `goat2-acp-mcp-bridge` beside `goat2-host`). Antigravity's sign-in helper runs on
`node` from the host's PATH; without it the runtime opens the sign-in page itself. `GOAT2_CODEX_BIN` (absolute path, e.g. a fake codex
app-server) overrides the Codex program; the engine process inherits the host environment except
`GOAT_*`, `T3CODE_*`, Codex identity variables and `GOAT2_HOST_TOKEN`. A relative data dir is made
absolute. `<dataDir>/generation` counts host starts.

The headless host probes the login shell for its environment by default. Set
`GOAT2_SHELL_PROBE=0` to opt out; desktop-prepared hosts skip the probe via
`GOAT2_SHELL_ENV=desktop`. Account lookup is bounded to two seconds, and the
whole startup environment discovery has a 12-second budget.

## Known limits

- A real Codex turn through the host is covered by the ignored test
  `tests/end_to_end.rs` `real_codex_turn_through_the_host` (needs a signed-in `codex`; run with
  `cargo test -p goat2-host --test end_to_end -- --ignored`).
