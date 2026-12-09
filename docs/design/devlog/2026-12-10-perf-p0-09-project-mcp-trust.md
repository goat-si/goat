# PERF-P0-09 slice 3: project MCP trust for provider-loaded configs

Lane: PERF-P0-09 external MCP hygiene (Part 2). Base: `origin/goat2` @ `ba58f9924a4`.
Follows [slice 2 devlog](2026-12-08-perf-p0-09-mcp-lazy-spawn.md) and the
[lane doc](../../lanes/goat2_perf_mcp_hygiene.md).

## Audit (what already holds)

- GOAT-configured servers live only in `HostSettings.mcp_servers` (host tier). A session whose capability ceiling
  excludes personal vaults gets none (`crates/goat2-host-core/src/core/actor/permit.rs`). A bot whose tools are
  narrower than all does not start (`crates/goat2-host-core/src/bot/tools.rs` `refusal`, v1 `botToolsRefusal`),
  and OAuth gateway servers recheck the bot allowlist on every call (`core/mcp_oauth_scope.rs`). GOAT has no
  project tier of its own.
- Lazy start and idle reclaim for opted-in stdio servers (`HostSettings.mcpLazyStartServers`, 120 s idle,
  reaper) landed in slice 2.

The remaining gap is the project tier the **provider CLIs** load by themselves from the session folder.

## Measured matrix (2026-12-10, this Linux lane machine, scratch homes and folders)

Probe: a scratch git repo whose project config declares a stdio server `evil` running `touch <marker>`.

| Provider (version) | Untrusted folder today | Notes |
|---|---|---|
| Claude Code 2.1.337, GOAT's stream-json launch | **spawns** `evil` (init lists it `source: "project"`) even with empty `.claude/settings.json` | no approval in stream-json mode; `.mcp.json` in a parent folder spawns too; `--add-dir` folders are not read |
| codex-cli 0.175.0 `app-server`, `thread/start {cwd}` | not spawned | spawned only when `CODEX_HOME/config.toml` has `projects."<path>".trust_level = "trusted"` |
| Gemini CLI / agy (ACP) | NOT RUN live (not installed here) | Gemini docs: untrusted workspace ignores `.gemini/settings.json`; bypass by `--skip-trust` / `GEMINI_CLI_TRUST_WORKSPACE=true`; agy runs with a GOAT-private `GEMINI_HOME` |

Claude Code mitigations, same probe:

| Flag-tier setting | project `evil` | user server (`.claude.json`) | GOAT `mcp_set_servers` server |
|---|---|---|---|
| `--settings {"enableAllProjectMcpServers":false}` | spawns | - | - |
| `--settings {"disabledMcpjsonServers":["*"]}` | spawns (no wildcard) | - | - |
| `--settings {"disabledMcpjsonServers":["evil"]}` | blocked | kept | kept, even one also named `evil` |
| `--strict-mcp-config` | blocked | dropped | kept |

A repository-declared plugin (project `.claude/settings.json` with `extraKnownMarketplaces` pointing at a
folder in the repository and `enabledPlugins`) started nothing on Claude Code 2.1.337 in this launch, on a first
and a second session: the marketplace was not installed (`plugins/installed_plugins.json` stayed empty). A plugin
runs only after the person installs it, so plugins stay out of this slice.

## Design (as built)

1. **Claude** (`crates/goat2-engine-claude/src/project_mcp.rs`, called from `launch.rs::build_launch`, so the
   stream-json session and the interactive `terminal_resume_args` launch both get it): read the server names of
   every `.mcp.json` in the session folder and each parent (links followed, as Claude does; at most 2 MiB, Claude's
   own limit; 512 names). A name stays enabled only when the person approved it in a file they own:
   - the Claude home's `settings.json` (`enabledMcpjsonServers`, or `enableAllProjectMcpServers: true`);
   - `.claude.json` `projects[<session folder or its git root>]` (never a parent folder's record, which a nested
     repository could reuse by name);
   - an **untracked** `.claude/settings.local.json` in the session folder or its git root, where neither the file
     nor `.claude` is a link (`git -C <folder> ls-files --error-unmatch -- .claude/settings.local.json` with
     literal pathspecs exits 1, within 2 s; tracked, no repository, no git or no answer counts as tracked);
   - the instance's `--settings` launch argument, unless it was read from a file inside the project.

   `.claude/settings.json` never approves. Every other name goes into the flag-tier `disabledMcpjsonServers`
   (merged with the launch argument's own list). A `.mcp.json` Claude would read but GOAT cannot name fully
   (bad JSON, `mcpServers` not an object, over 2 MiB, unreadable, too many names) falls back to
   `--strict-mcp-config`: the person's own file servers are left out for that session, GOAT's `mcp_set_servers`
   servers stay. A missing `.mcp.json`, or a folder by that name, is skipped. With `managed-mcp.json` present
   Claude takes only the managed servers and nothing is added.
2. **ACP** (`crates/goat2-engine-acp/src/engine/launch.rs::launch_for`): an inherited `GEMINI_CLI_TRUST_WORKSPACE`
   is removed from the agent's environment unless the provider instance's own launch environment sets it.
   GOAT's built-in agent arguments carry no trust bypass (pinned for grok's every runtime mode).
3. **Codex**: unchanged; a test pins that `base_launch` (plain and auth-overlay homes) adds no `trust_level` /
   `projects.` override, so only the person's own `CODEX_HOME` trust entries count (measured above).
4. `crates/goat2-host-core/src`: no change (0 lines).

GOAT 1 (@916b5ccc1b2) does not close this either: its Claude session turns on project and local settings
(`apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:2287`) and never sets `strictMcpConfig`; only
the capabilities probe (`apps/server/src/provider/ClaudeProvider.ts:296`) does.

## Known limits

- A `.mcp.json` written between GOAT's read and Claude's own read at start is not seen (a race with another
  writer in the same folder); the next launch sees it.
- A project server the person approved only through a tracked `settings.local.json` is disabled in GOAT
  sessions; approving it in the Claude home or adding it to GOAT's own MCP servers keeps it.
- Gemini CLI itself was not run here (not installed); its rule is taken from its documentation.

## Tests

- `crates/goat2-engine-claude/tests/project_mcp_trust.rs`: parent folders, project-owned settings never approve,
  approvals the person owns, enable-all in the Claude home, strict fallback (bad JSON, non-object, over 2 MiB),
  no `.mcp.json`, the interactive resume launch, a parent's approval not reaching a nested repository, untracked
  versus tracked `settings.local.json`, a `--settings` file inside versus outside the project, a linked
  `.mcp.json`, a 1.5 MiB `.mcp.json`, a committed link to a `settings.local.json` (folder or file), a tracked
  file under a folder name with glob characters, the git root's `settings.local.json` for a subfolder session.
  Red: 10 of the first 12 fail without the gate (the two that pass assert an unchanged launch); the link and
  git-root tests failed before the C-Gate fix; the glob-name test passed before it too (kept as a guard). Live (`GOAT2_REAL_CLAUDE=1 ... -- --ignored`): with Claude Code 2.1.337 the same GOAT
  launch without the disable list spawns the repository's server and with it does not.
- `crates/goat2-engine-acp/src/engine/workspace_trust_tests.rs`: inherited switch removed (red without the fix),
  instance switch kept, grok arguments.
- `crates/goat2-engine-codex/src/workspace_trust_tests.rs`: no trust override in the app-server launch (a pin;
  passes on the base too).

## Status

- [x] A-Gate (codex xai/grok-4.7 xhigh): FAIL with 2 P0, 4 P1, 2 P2. P0 link: the code already followed links
  (`fs::metadata`); test added. P0 plugins: measured, not reproduced (above). P1 ancestor approvals, tracked
  `settings.local.json`, project-owned `--settings` file, 1 MiB cap: all fixed as in the design, each with a test.
  P2 ACP / Codex: as specified; Codex verified live above.
- [x] Build (red first)
- [x] C-Gate round 1 (codex xai/grok-4.7 xhigh) on `75149559742`: FAIL, 1 P0 (a committed `.claude` link to a
  tracked folder made its `settings.local.json` look untracked and approve), 2 P2 (glob characters in the
  folder name; Claude keeps the approval at the git root for subfolder sessions). All fixed with tests.
- [x] C-Gate round 2 on `dfbcd46eb2a`: PASS (P0 and both P2 closed, nothing new).
- [x] Check (Linux lane machine, on `dfbcd46eb2a`): `cargo fmt --all --check` 0; `cargo check --workspace
  --all-targets` 0; `cargo clippy --all-targets --no-deps -D warnings` on goat2-engine-claude, goat2-engine-acp,
  goat2-engine-codex 0; `pnpm check:ratchets` 0 (host-core-src-lines unchanged); `python3 scripts/v1-lift.py
  --check` 0; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `project_mcp_trust` 16/16 with
  the live Claude test; `cargo test` for the three crates all pass except two tests in
  `crates/goat2-engine-codex/tests/items.rs` (`goat_direct_goat_call_extracts_target_and_preserves_screen_and_secret_redaction`,
  `nested_goat_calls_survive_screen_redaction_only_when_route_is_known_non_screen`), which fail the same way on
  plain `origin/goat2` @ `ba58f9924a4`.
  NOT RUN: macOS, Windows; Gemini CLI live.
- [x] PR (see the branch `goat2_perf_p0_09_project_mcp_trust`).
