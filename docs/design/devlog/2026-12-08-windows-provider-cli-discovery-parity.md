# Windows provider CLI discovery parity (carry #4456)

## Goal

On Windows, a provider CLI installed with its vendor's official per-user installer is found and
started by GOAT 2 even when the host started before the installer added the folder to the user
PATH (a GUI host keeps the PATH it started with). This is one carry of contributor PR #4456
(luvs01: Codex Store app, Devin Desktop, Antigravity) completed for every provider GOAT 2 starts by
a bare name.

## Baseline & Audit Evidence

Baseline `origin/goat2` a94647afc48 (2026-12-08). #4456 head a5a4862caad, cherry-picked unchanged
as 95c987daf1b (author luvs01).

How each driver resolves its CLI on Windows before this change (read from code, inferred):

- Codex (`crates/goat2-engine-codex/src/windows_program.rs`): native PATH hit, verified npm shim
  (#4150); #4456 adds the registered Store package's `app\resources\codex.exe`.
- Claude (`crates/goat2-engine-claude/src/windows_program.rs`): native PATH hit, npm shim, then
  `%USERPROFILE%\.local\bin\claude.exe` (the native installer, which leaves PATH alone).
- ACP (`crates/goat2-engine-acp/src/registry/command_path.rs`, `process.rs`, `windows_shim.rs`):
  PATH with PATHEXT for the probe and registry; npm shim following at launch; #4456 adds `agy` and
  the Devin Desktop copy of `devin` after a PATH miss, in `command_path` only. Grok and fx probes
  report `command_path`'s file but launch through `process::resolve_launch`.
- SDK (`crates/goat2-engine-sdk/src/process.rs`): npm shim following only (Pi, OmO).
- Engine helper (`apps/engine-helper`): Cursor runs through `@cursor/sdk` and refuses a CLI
  binary; OpenCode resolves PATH and npm shims (`engines/opencode/windowsBinary.ts`); Muse runs
  `muse` with `execFile`.

Installer layouts were read on 2026-12-08 from the vendors' own scripts and docs (observed: the
script text, fetched over HTTPS) and with an Aside research session for docs and the remaining
registry agents (reported by that session, each with its URL).

| Provider (command) | Official Windows install method(s) | Path on disk | Installer edits user PATH | GOAT 2 after this change | Source |
|---|---|---|---|---|---|
| Codex (`codex`) | `irm https://chatgpt.com/codex/install.ps1 \| iex`; npm `@openai/codex`; Microsoft Store app; WinGet `OpenAI.Codex` | `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe` (junction to the current release's `bin`); npm shim; Store package `app\resources\codex.exe` | yes (standalone) | standalone **added here**; npm shim (#4150); Store package (#4456, observed by luvs01 on Windows, not in OpenAI's docs) | https://chatgpt.com/codex/install.ps1 (`$defaultVisibleBinDir = Join-Path $env:LOCALAPPDATA "Programs\OpenAI\Codex\bin"`), https://raw.githubusercontent.com/openai/codex/main/README.md |
| Claude Code (`claude`) | `irm https://claude.ai/install.ps1 \| iex`; WinGet `Anthropic.ClaudeCode` (portable); npm | `%USERPROFILE%\.local\bin\claude.exe`; WinGet `Links\claude.exe`; npm shim | native: no; WinGet: yes | already covered (native path and npm shim); WinGet is on PATH | https://code.claude.com/docs/en/troubleshoot-install.md, https://downloads.claude.ai/claude-code-releases/bootstrap.ps1 |
| Devin (`devin`) | `irm https://static.devin.ai/cli/install.ps1 \| iex` (same script as cli.devin.ai/install.ps1); Devin Desktop | `%LOCALAPPDATA%\devin\cli\bin\devin.exe`; Desktop copy `%LOCALAPPDATA%\Programs\Devin\resources\app\extensions\windsurf\devin\bin\devin.exe` | yes (CLI); Desktop puts only `devin-desktop` on PATH | CLI **added here**, tried first; Desktop copy (#4456, observed by luvs01: `devin 3000.10.48`, not in Devin's docs) | https://cli.devin.ai/install.ps1 (`$EntryExe = Join-Path $EntryBinDir ("{0}.exe" -f $BinaryName)`), https://docs.devin.ai/cli.md |
| Antigravity (`agy`) | `irm https://antigravity.google/cli/install.ps1 \| iex`; `install.cmd` | `%LOCALAPPDATA%\agy\bin\agy.exe` | the script hands off to `agy.exe install` | covered (#4456; path now confirmed from the script) | https://antigravity.google/cli/install.ps1 (`$TARGET_DIR = Join-Path $env:LOCALAPPDATA "agy\bin"`), https://antigravity.google/docs/getting-started/?tab=cli |
| Grok (`grok`) | `irm https://x.ai/cli/unified/install.ps1 \| iex` (docs); `https://x.ai/cli/install.ps1` | `%USERPROFILE%\.grok\bin\grok.exe` (unified: a copy of `agent-host.exe`) | yes (prepends) | **added here**, probe and launch (`process::resolve_launch`) | https://docs.grok.com/build/overview.md, https://x.ai/cli/unified/install.ps1 (`$binDir = Join-Path $grokHome 'bin'`), https://x.ai/cli/install.ps1 |
| OmO (`omo`) | `irm get.omo.dev/install.ps1 \| iex`; npm `omo-ai` | `%USERPROFILE%\.local\bin\omo.exe` (`$HOME\.local\bin`) | yes (prepends) | **added here** (SDK launch); npm shim already followed | https://omo.dev/docs/install, https://get.omo.dev/install.ps1 (`$exe = Join-Path $dir 'omo.exe'`) |
| Pi (`pi`) | `irm pi.dev/install.ps1 \| iex`; npm `@earendil-works/pi-coding-agent` | `%USERPROFILE%\.pi\agent\bin\pi.cmd` (Node launcher, no `pi.exe`); npm shim | asks | npm shim covered; the managed `pi.cmd` launcher is **not** added (GOAT runs no `.cmd`) | https://docs.pi.dev/latest/quickstart, https://pi.dev/install.ps1 |
| Muse Code (`muse`) | `irm dev.meta.ai/install.ps1 \| iex` | `%LOCALAPPDATA%\Programs\muse\muse.cmd` running `.muse-launcher.ps1`; the binary's place is the launcher's | yes | **not** added: only a script launcher at a fixed place | https://developer.meta.ai/docs/muse-code, https://dev.meta.ai/install.ps1 |
| OpenCode (`opencode`) | Chocolatey, Scoop, npm `opencode-ai`, mise, Docker; WSL recommended | package-manager shims on PATH; the bash `opencode.ai/install` runs only under Git Bash and writes `$HOME/.opencode/bin` without a Windows PATH entry | n/a | not added: no native Windows installer; PATH and npm shims already handled in `windowsBinary.ts` | https://opencode.ai/v1/docs, https://opencode.ai/install |
| Cursor (`agent`) | `irm 'https://cursor.com/install?win32=true' \| iex` | `%LOCALAPPDATA%\cursor-agent\agent.cmd` / `cursor-agent.cmd` + bundled `node.exe` | yes (prepends) | not applicable: GOAT's Cursor engine runs through `@cursor/sdk` and refuses a CLI binary | https://cursor.com/install?win32=true |
| fx (`fx`) | none on Windows ("fx runs on macOS and Linux") | n/a | n/a | not applicable | https://fx.sh/docs/getting-started/installation.md |
| MiniMax Code (`mcode`), Oh My Pi (`omp`) | npm / `curl \| sh` presets | npm shim | n/a | npm shim covered; no Windows native installer checked | `crates/goat2-engine-acp/src/registry/local_presets.rs` |
| ACP registry agents (Gemini, Qwen, Kiro, Copilot, Goose, Amp, Droid, Kimi, Auggie, Vibe) | npm/uvx/binary distributions, some with their own `install.ps1` | e.g. Goose `%USERPROFILE%\.local\bin\goose.exe`, Amp `%USERPROFILE%\.amp\bin\amp.exe`, Droid `%USERPROFILE%\bin\droid.exe`, Kimi `%USERPROFILE%\.kimi-code\bin\kimi.exe`; Qwen and Copilot use `.cmd`/WinGet | varies | not added: GOAT launches registry agents from their registry distribution (installed into GOAT's own data dir), not by a bare name on PATH | Aside session report with per-vendor URLs (2026-12-08) |

## Decisions

- One table, `crates/goat2-engine-api/src/windows_installs.rs`, read by every driver (ACP, SDK,
  Codex); drivers do not depend on each other and all depend on goat2-engine-api.
- Order: an explicit path, then PATH (and the npm shim follower), then the vendor's standalone CLI,
  then a copy bundled in a desktop app (Devin CLI before Devin Desktop; Codex standalone before the
  Store package).
- ACP and SDK (agy, devin, grok, omo) take an install only when PATH has nothing at all for the
  bare name: no file under any PATHEXT extension and no native `<name>.exe` where std's Windows
  lookup looks (child PATH, the host's program folder, the system folders, the host PATH), whatever
  PATHEXT says. A script GOAT will not run keeps the launch and its refusal, as #4456's ACP
  resolver did (review round 2).
- For those names the ACP probe reports the file the launch starts: the exe an npm shim runs, else
  std's native exe in std's order, else the install; the launch (`process::resolve_launch`, now
  given the child's variables) and the probe read the same child environment.
- Codex keeps #4456's own rule: a `codex.cmd` GOAT refuses does not stop the standalone or Store
  CLI (#4456's motivating machine had an unrelated `codex.cmd` first on PATH), but a native
  `codex.exe` anywhere std looks does. The round-2 reviewer asked that a refused script block this
  too; that would undo #4456's fix, so it is left as an owner decision.
- Only native `.exe` files at fixed places count; a script there, a relative or empty root and a
  moved install (`GROK_BIN_DIR`, `GROK_HOME`, `OMO_INSTALL_DIR`, `CODEX_INSTALL_DIR`) are not
  looked for. Pi, Muse and Cursor ship script launchers only, so they stay out under the
  no-shell rule.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_carry_4456_win_provider_parity | lane CARRY-4456-WIN-PROVIDER-PARITY | #4456 (95c987daf1b, luvs01) plus 3b8e5224bf1, a41f262352e, 2587bcafcae and this devlog | pushed for review (2026-12-08) |

## Verification Proofs

Observed on 2587bcafcae (macOS host):

- Red before green: the Devin CLI / Grok test run against #4456's resolver alone failed
  (`left: None`, `right: …\devin\cli\bin\devin.exe`), and passes with this change.
- `cargo test --locked -p goat2-engine-codex -p goat2-engine-acp -p goat2-engine-claude -p goat2-engine-sdk -p goat2-engine-api`:
  exit 0, 101 test binaries, 1831 passed, 0 failed, 6 ignored.
- `cargo clippy --locked -p goat2-engine-codex -p goat2-engine-acp -p goat2-engine-claude -p goat2-engine-sdk -p goat2-engine-api --tests --no-deps -- -D warnings`: exit 0.
- `cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`
  (0 findings), `python3 scripts/check-layers.py --manifests` (0 violations), `git diff --check`: pass.
- Independent review (Codex gpt-6.1-terra, xhigh, read-only), two rounds: round 1 found three P1s
  (PATHEXT vs std's `.exe`, probe/launch file identity, Codex foreign wrapper); round 2 found the
  probe identity for an earlier script before a later exe, and asked that a refused script block
  every fallback. All fixed in 2587bcafcae except Codex's carried #4456 rule (see Decisions).

Reported by the coordinator, real Windows x64 at 002686239e4: `goat2-engine-codex` did not compile
(`std_finds_native` was renamed `std_native` in round 2 but one call kept the old name), and two
`command_path` tests found the machine's own `%USERPROFILE%\.grok\bin\grok.exe` through the host
PATH that std's folder list includes. Fixed after that: the Codex call; std's folders are now
passed in (`use_installed_fallback`, `resolve_executable_in`), the host's in production and none
in tests, so an installed CLI on the test machine no longer leaks in.

NOT RUN: Windows compilation and tests of the `cfg(windows)` code (no Windows target on this
host; the `#[cfg(windows)]` Codex tests and the ignored Store-app smoke); a real Windows install of
each CLI; the packaged app end to end; full CI.

## Open Gaps

1. Windows verification of this branch (compile, `cargo test` of the four engine crates, and one
   real install each of Grok, the Devin CLI, OmO and standalone Codex started by GOAT).
2. Owner decision: whether a `codex.cmd` GOAT refuses should block Codex's install fallback
   (round-2 reviewer) or not (#4456 as carried).
3. Not covered on purpose: the Pi managed installer's `pi.cmd`, Muse's `muse.cmd` launcher and
   Cursor's `agent.cmd` (scripts only), WinGet portable links (on PATH), and ACP registry agents'
   own installers (GOAT launches registry distributions).
