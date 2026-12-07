# Windows provider readiness and runtime updates (lane P)

Branch `goat2_win_provider_detect`, base `origin/goat2` @ `48779df28aa`.

## What PC1 showed (2026-12-07, measured)

PC1 = DESKTOP-7ITA50E, Windows 10.0.26200, GOAT 2 nightly .20261207.2 host as the scheduled task `\GOAT 2\goat2-host` (HOME unset in the host's environment).

| Provider | On PC1 | GOAT 2 showed | Verdict |
|---|---|---|---|
| codex | npm global (`%APPDATA%\npm\codex.cmd`), 0.174.0, `codex login status` = Logged in using ChatGPT, app-server `account/read` returns a chatgpt account | not ready, not signed in (8 models kept) | **wrong**: the in-memory credential-rejection mark from one refused turn stayed on until a later turn completed; after a turn completed on PC1 the same diagnose turned ready |
| claudeAgent | native `%USERPROFILE%\.local\bin\claude.exe` 2.1.337, `claude auth status` `loggedIn:false` | not signed in | correct |
| grok | `%USERPROFILE%\.grok\bin\grok.exe` 1.0.104, no xAI sign-in in GOAT's grok slot | not signed in | correct (models come from OpenCodex API keys in the user's own ~/.grok config, outside GOAT's slot) |
| cursor | no Cursor CLI; GOAT's Cursor sign-in lives in GOAT's data dir | not signed in | correct |

Probe channel note: a probe thread launched on PC1 over Pen ran the read-only parts but refused to start provider CLIs and treated the requester's follow-up as an unverified permission expansion; `thread.report_result` is refused for launched (non-worker) threads. The CLI checks ran over SSH instead.

## Plan

1. **Codex sign-in rejection is re-verified by the probe.** When an instance carries the rejection mark and the fresh probe reads a ChatGPT account, the probe asks Codex to refresh the sign-in (`account/read {refreshToken:true}`, the existing `AuthFlows::refresh_account`). A confirmed refresh clears the mark and the provider shows ready; a failed refresh keeps "Sign-in rejected". API keys keep today's rule (only a sign-in, sign-out or a completed turn clears it), because nothing short of a turn proves a key.
2. **Windows runtime install detection and npm updates** (`crates/goat2-host-service/src/service/runtime_install_windows.rs`, wired in `fleet_updater.rs`), replacing the blanket `WINDOWS_RUNTIMES` refusal for this machine:
   - probe in-process: PATH + PATHEXT lookup of each runtime program, the provider's recorded binary, later copies on PATH; no shell.
   - npm global: a shim (`.cmd`/`.ps1`/extensionless) beside `node_modules\<package>\package.json`, or an exe inside `<prefix>\node_modules\<package>\`. Version from the package's `package.json`. Update runs `node.exe <npm-cli.js> install -g --prefix <prefix> --allow-scripts=<package> <package>@<version>` directly (no cmd.exe), with the npm whose `prefix -g` matches the prefix; otherwise refused with the reason.
   - native self-updating: Claude Code's native `%USERPROFILE%\.local\bin\claude.exe` runs `claude.exe update`.
   - honest refusals: winget, Scoop, Chocolatey, Volta, pnpm, bun, WindowsApps, OpenCodex (its update is a POSIX launcher flow), anything unproven.
   - children start with `CREATE_NO_WINDOW`.
   - remote Windows machines reached over SSH keep a refusal (`sh -c` does not exist there); each Windows host checks its own runtimes.
3. **Audit ledger** of the rest of the Windows provider/runtime surface (terra audits A/B/C), severity-ordered with fixes; P0/P1 items fixed in this lane when small, the rest filed forward.

## Verification

- Failing-first unit tests: rejection re-verify (fake Codex transcript), Windows classifier (pure), Windows probe + npm update end to end with fake `node.exe`/shim files in a temp dir (runs on Unix too: the Windows probe takes PATH/PATHEXT as inputs).
- `cargo test -p goat2-host-service runtime_install`, `-p goat2-engine-codex` focused, `cargo clippy` on touched crates.
- PC1 post-merge: provider.diagnose codex after a refused turn; fleet check shows the npm-installed codex with an update offer.
- Linux (lidge) post-merge run of the touched crates' tests.

NOT RUN until done: listed in the D section below.


## Plan amendment (same day, from the audits and the clean machine)

Clean-machine evidence (Aside exec on Devin's Windows Server 2022, Node 24 preinstalled, 2026-12-07): `npm i -g @openai/codex @anthropic-ai/claude-code` leaves only shims (`codex`, `codex.cmd`, `codex.ps1`, same for claude) in the npm prefix, which there is the Node folder itself (`npm prefix -g` = the Node dir; on PC1 it is `%APPDATA%\npm`). `codex.cmd` runs `node ...\node_modules\@openai\codex\bin\codex.js`; the native binary is nested at `@openai\codex\node_modules\@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe`. `claude.cmd` starts `node_modules\@anthropic-ai\claude-code\bin\claude.exe` directly. Claude's native installer puts `claude.exe` in `%USERPROFILE%\.local\bin` and does not add it to PATH (it also removed the npm copy). PC1's Codex worked only because its binary path had been set by hand to the vendor exe (`provider-instances.json`).

Added units:

4. **npm Codex on a fresh Windows machine is found**: a bare `codex` whose first PATH hit is npm's `codex.cmd`/`codex.ps1` resolves to the package's own platform binary, only when the shim names `node_modules\@openai\codex\`, the package.json beside it is `@openai/codex`, and the binary exists. This reverses the 2026-12-05 drop of the npm mapping (`effabf6b8f0`) because this lane's brief requires an installed npm Codex to be detected; the checks keep any other script refused.
5. **Claude Code on Windows is found**: PATH by PATHEXT (native exe), npm's `claude.cmd` followed to the package's `claude.exe` (shim and package checked), else the native installer's `%USERPROFILE%\.local\bin\claude.exe`.
6. **A remote launch refuses a model the receiving machine's provider does not offer** (inherited or explicit) before the thread exists, naming what it offers (PC1 accepted the Mac's `codex` + `anthropic/claude-opus-5-5` and Codex refused it at turn time).
7. **HOME-unset fallbacks**: Codex instance layouts and Claude's `~/` settings path use `USERPROFILE` when HOME is unset (the scheduled-task host has none).


## Windows provider/runtime ledger (severity-ordered)

Sources: terra source audits A (codex/claude/sdk), B (ACP), C (host surfaces), review rounds 1-2, Lane N research handoffs, PC1 measurements and the clean-machine probe. OBSERVED = proved from source or measured; INFERRED = from source reading only.

| Sev | Where | What a Windows user sees | Status |
|---|---|---|---|
| P1 | `crates/goat2-engine-codex/src/engine.rs` probe_instance(_full), `auth.rs` Rejections | One refused Codex turn showed a working ChatGPT sign-in as "not signed in" until some later turn completed (PC1, OBSERVED; cleared live once a turn completed there) | **fixed**: the probe re-verifies a marked ChatGPT sign-in with Codex's own refresh; the mark clears at the refresh's close only if no turn result and no other credential change came after the check began |
| P1 | `crates/goat2-engine-codex/src/windows_program.rs` | `npm i -g @openai/codex` leaves only shims on PATH, so a fresh machine's Codex is refused ("is a script"); PC1 worked only through a hand-set binary path (OBSERVED) | **fixed**: npm's `codex.cmd` is followed to the package's platform binary (nested or hoisted), only when the shim's command line starts `node_modules\@openai\codex\bin\codex.js` and the package.json names `@openai/codex` |
| P1 | `crates/goat2-engine-claude/src/process.rs` resolve_program | npm Claude Code (only `claude.cmd`) and the native install (`%USERPROFILE%\.local\bin\claude.exe`, which its installer leaves off PATH) read as not installed (clean machine, OBSERVED) | **fixed** (`windows_program.rs`) |
| P1 | `crates/goat2-host-service/src/service/fleet_updater.rs` runtime_command | Every Windows runtime row refused: "GOAT cannot tell how runtimes are installed on Windows yet" | **fixed**: `runtime_install_windows.rs` probes in-process and updates npm installs via `node.exe npm-cli.js install -g --prefix`, native Claude via `claude.exe update`; honest refusals for winget/Scoop/Chocolatey/Volta/pnpm/bun/Store/OpenCodex |
| P1 | `crates/goat2-host-core/src/mcp/remote_dispatch.rs` execute_remote_launch | A remote launch carrying the sender's model (`codex` + `anthropic/claude-opus-5-5`) was accepted on PC1 and refused by Codex at turn time (OBSERVED) | **fixed**: refused before the thread exists, naming the models this machine offers |
| P1 | `crates/goat2-engine-claude/src/auth.rs:159` | In-app Claude sign-in returns Unsupported on every non-Unix platform; PC1's signed-out Claude cannot be signed in from GOAT (OBSERVED) | forward: Windows sign-in flow (terminal/browser), until then an explicit "run claude auth login there" path |
| P1 | `crates/goat2-engine-codex/src/home_layout.rs:197` | Additional Codex account instances (private home overlays) are Unsupported on Windows (OBSERVED) | forward |
| P1 (cond.) | `crates/goat2-engine-acp/src/process.rs:244`, `probe_support.rs:175` | ACP agents given as bare names are not resolved by PATHEXT before spawn; npm-installed ACP agents (`.cmd` shims) may be detected but fail to start (INFERRED) | forward |
| P2 | `crates/goat2-engine-acp/src/probe_support.rs` executable_exists | Read `PATH`/`PATHEXT` case-sensitively; Windows blocks spell it `Path` (PC1), so a spawn failure was classified against `/usr/bin:/bin` | **fixed** (case-insensitive on Windows) |
| P2 | `crates/goat2-engine-codex/src/engine.rs` instance_layout, `crates/goat2-engine-claude/src/text_generation.rs` resolve_path | HOME unset (scheduled-task host): shared `.codex` and `~/` settings resolved under the host's working folder | **fixed** (USERPROFILE fallback) |
| P2 | `fleet_updater.rs` runtime_command (remote) | A Mac checking a Windows peer over SSH sent `sh -c` | **fixed**: refused with the reason (each Windows host checks its own runtimes) |
| P2 | codex/claude/sdk `process.rs` kill paths | Stop or a probe timeout kills only the direct child on Windows (no Job Object); provider helpers may linger (INFERRED) | forward |
| P2 | `crates/goat2-engine-acp/src/agents/grok_slots.rs:210` | GOAT's isolated GROK_HOME slot does not see the user's ~/.grok models/keys; PC1's grok shows signed out with 2 built-in models while the user's own grok lists ~150 OpenCodex models (OBSERVED) | forward (product decision: import or explain) |
| P2 | `crates/goat2-engine-acp/src/registry/archive.rs:340` | ZIP symlink entries extracted as plain files on Windows (INFERRED) | forward |
| P2 | `crates/goat2-engine-claude/src/probe.rs:531-565` | A slow first `claude.exe --version` (381 MB, Defender scan) can read as "not installed" (Lane N, INFERRED) | forward |
| P2 | host env refresh (`apps/desktop/src/shell/DesktopShellEnvironment.ts:3`, service task XML) | A long-lived Windows host never picks up a CLI installed after it started (no registry Path refresh) (Lane N, INFERRED) | forward |
| P3 | `probe_grok.rs:775`, `grok_probe_diag.rs:228,303` | Grok drift diagnostics ignore `.exe` names and compare unrelated `agent` binaries | forward |
| tooling | Pen-launched probe thread | A thread launched on PC1 refused to run the provider CLIs and treated the requester's follow-up as an unverified permission change; `thread.report_result` is refused for launched (non-worker) threads although the launch brief said to use it | forward (GOAT docs/brief) |


## Evidence: Devin clean-machine probes (Aside exec)

1. 2026-12-07 `2026-12-07_dUBqXUzW2GlLSBOw` (Windows Server 2022, Node 24 preinstalled in a tool cache, no winget): npm prefix = Node folder; npm shims `codex`, `codex.cmd`, `codex.ps1` (+ claude); `codex.cmd` last line `... "%_prog%"  "%dp0%\node_modules\@openai\codex\bin\codex.js" %*`; `claude.cmd` last line `"%dp0%\node_modules\@anthropic-ai\claude-code\bin\claude.exe"   %*`; Codex binary nested at `@openai\codex\node_modules\@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe` (not hoisted); Claude's native installer put `claude.exe` in `%USERPROFILE%\.local\bin`, left it off PATH and removed the npm copy.
2. 2026-12-07 `2026-12-07_InZxSxOSTloHCNK9` (fresh copy of the same box): the PATH variable is spelled `Path` in the process env, HKCU (REG_EXPAND_SZ), HKLM (REG_SZ) and a scheduled task's env; HOME does not exist in a scheduled task's env; PATHEXT only in HKLM. npm `grok.cmd`/`gemini.cmd` last lines follow the same cmd-shim form (`...\@vibe-kit\grok-cli\dist\index.js`, `...\@google\gemini-cli\bundle\gemini.js`). WindowsApps aliases: `bash.exe`, `wsl.exe`, `wslconfig.exe`, all length 0. Lane W PR #4136 @ `99083bdb8cd` built (23m27s) and run hidden 120 s: no console/Terminal window seen (poll ~125 ms, screenshots at 30/90 s); no provider CLI was launched in that run. Sent to lane W.


## Coordinator Devin sweep (2026-12-07, nightly .20261207.2 host via install-goat2-server.ps1, Windows Server 2022)

| # | Finding | Lane P disposition |
|---|---|---|
| 1 | Codex `installed=true, state=error`: `C:\npm-global\codex.CMD is a script and GOAT starts no shell` (npm prefix `C:\npm-global`, not `%APPDATA%\npm`) | fixed in `3f4a5f0ed4f`: the shim is followed from its own folder, whatever the prefix |
| 2 | Claude `not found at claude`; native `claude.exe` in `%USERPROFILE%\.local\bin`, off Path | fixed in `3f4a5f0ed4f` |
| 3 | grok resolved to `grok.CMD` (npm `@vibe-kit/grok-cli`, a different product from xAI's grok), "Failed to execute Grok CLI health check" with 1 model | forward: ACP probes spawn a `.cmd` path (ledger row "ACP bare names"); the driver should also tell a foreign `grok` from xAI's |
| 4 | Gemini CLI installed; GOAT 2 has no Gemini provider | recorded only |
| 5 | PATH inheritance was not the cause (the host saw the npm folder) | consistent with PC1 and the scheduled-task probe |
| 6 | `goat2 provider list/check` hides binaryPath, installed, cli, version and message | forward (P2): a user cannot see why detection failed |
| 7 | Desktop first run: `engine unavailable: fx: program not found` (fx missing from `resources\bin`) and a blank `Administrator: ...powershell.exe` console | owned by lane W (fx packaging and the console), not engine resolution |

## Windows and Linux runs

- Pre-merge, PC1 at `c89e42bc22f` (branch head, same tree as the squash apart from goat2's newer commits): `cargo test -p goat2-engine-codex --lib windows_program` 12 passed; `-p goat2-host-service --lib -- runtime_install fleet_updater::install_tests` 19 passed, 1 ignored (live fleet dry run); `-p goat2-engine-codex --lib rejection_tests` 2 passed.
- Pre-existing Windows test-compile breaks found on PC1 (not touched here; forward, P3): `crates/goat2-engine-claude/src/probe.rs:1590` calls `crate::test_script`, gated `cfg(all(test, unix))` in `lib.rs:29`, so the Claude crate's lib tests do not build on Windows; `crates/goat2-host-core/src/code_join_tests.rs:25` and `tailnet_tests.rs:131` use `tokio::net::UnixListener`.

- Post-merge Linux (lidge) at `3f4a5f0ed4f`, RUST_TEST_THREADS=4: `goat2-engine-codex --lib -- windows_program rejection_tests` 12 passed; `--test auth` 21 passed; `goat2-engine-claude --lib` 96 passed; `goat2-host-service --lib` 386 passed, 1 ignored; `goat2-host-core --lib a_remote_launch_refuses` 1 passed.
- Post-merge Windows (PC1) at `3f4a5f0ed4f`: `goat2-engine-codex --lib -- windows_program rejection_tests` 14 passed; `goat2-host-service --lib -- runtime_install fleet_updater::install_tests` 19 passed, 1 ignored; `cargo check -p goat2-engine-claude -p goat2-host-core -p goat2-host-service -p goat2-engine-acp --lib` clean.

## Done (2026-12-07)

Landed `3f4a5f0ed4f` (PR #4150). Rejected direction: refreshing a marked sign-in through the proactive-refresh path cleared the mark unconditionally (review r2 P1); the probe now clears it only at its own refresh's close when nothing newer happened. Substring checks on npm shims were replaced by parsing cmd-shim's command line (review r2 P1). What would refute this: an npm or Node release that writes a different `.cmd` shim form, or moves Codex's platform package, would make both resolvers refuse again; the clean-machine probe is the check.

NOT RUN: live fleet update on PC1 (ignored `live_dry_run_prints_detected_install_kinds`; PC1's real npm Codex was not updated); a Windows run of the end-to-end fleet updater test (it is `cfg(unix)`, fake binaries are sh scripts); Claude crate lib tests on Windows (pre-existing test build break above).
