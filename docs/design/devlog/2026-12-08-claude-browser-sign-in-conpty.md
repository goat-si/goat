# Claude browser sign-in on every OS, Windows ConPTY for Claude and ACP terminal sign-in

Lane FIX-WIN-PROVIDER-AUTH, branch `goat2_fix_win_provider_conpty_auth`, base `origin/goat2` @ `dde1e28818`. Class C3 (two engine crates + engine-api seam + one UI component; no wire-schema change).

## Problem

- Windows: Settings > Providers > Claude has no Sign-in button (`crates/goat2-engine-claude/src/engine.rs:519` `can_authenticate: cfg!(unix)`, `auth.rs` returns `Unsupported` off Unix). ACP hides `terminal` methods off Unix (`crates/goat2-engine-acp/src/sign_in.rs:547,713-718`).
- The probe tells people to run bare `claude auth login` (`probe.rs:788`), but GOAT runs Claude with `CLAUDE_CONFIG_DIR=<dataDir>/claude-home`, so a login in the person's own terminal lands in `~/.claude` and GOAT still reads signed out.
- On every OS the Claude sign-in looks like a raw terminal: the UI's terminal branch replaces the "Open browser / Copy link" actions (`apps/web/src/providers/ProviderDetail.tsx` terminal step).

## What the real CLI does (Claude Code 2.1.288 macOS, 2.1.337 win32-x64 binary read)

Measured with a scratch `CLAUDE_CONFIG_DIR` and a recording `BROWSER` stub:

- It prints `Opening browser to sign in…`, then an OSC 8 hyperlink to the manual URL `https://claude.com/cai/oauth/authorize?...&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback...`, then `Paste code here if prompted >`.
- It hands `BROWSER` (spawned with the URL as one argument, no shell, on macOS/Linux) the one-click URL whose `redirect_uri` is `http://localhost:<port>/callback`: approving in the browser finishes the login with no code to paste.
- Windows build: `BROWSER` may be a quoted program path followed by arguments; the URL is appended as one argument with `"` rewritten to `%22`; without `BROWSER` it uses `rundll32 url,OpenURL`.
- The sign-in host is `claude.com` (older builds: `claude.ai`, `console.anthropic.com`).

## Design

1. **Capture the one-click URL.** Each Claude flow makes a private scratch folder (0700 on Unix, under the OS temp dir, removed when the flow ends) holding a capture helper, and sets `BROWSER` to it:
   - Unix: `capture.sh` (`#!/bin/sh`, writes `"$1"` to `url.tmp`, then `mv -f` to `url`); the folder path is single-quoted in the script.
   - Windows: `capture.ps1` run as `"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "<dir>\capture.ps1"`. With `-File` the URL arrives as a literal `$args` string, never evaluated. The helper is skipped (no `BROWSER`) when the folder path holds a character cmd or PowerShell could read specially (`" % ^ & | < > ! '` or a control character).
   - The flow's wait loop reads `url` (bounded 16 KiB), validates it and publishes it as `authorization_url`. The UI already opens `authorization_url` once for a flow it started.
2. **Printed URL fallback.** The output reader strips ANSI (CSI + OSC) per line and validates the first https URL. Without a helper it is published at once; with a helper it is published only when no captured URL arrived within 5 s (the CLI could not run `BROWSER`). A captured URL later replaces a printed one.
3. **URL validation (all OSes).** `https` only; host `claude.ai`, `claude.com`, `anthropic.com` or a subdomain of one; no user info, no explicit port; printable ASCII without space, quotes, `<>`, backslash or backtick; at most 16,384 bytes.
4. **Terminal stays as fallback.** The terminal interaction and `respond` stay (`METHOD_ID = "claude-login"`, method type `terminal`), so the manual "paste the code" path keeps working (remote viewer whose browser cannot reach the host's localhost callback).
5. **Windows ConPTY** (`crates/goat2-engine-api/src/conpty.rs`, `#[cfg(windows)]`, shared by both drivers): two anonymous pipes, `CreatePseudoConsole`, `STARTUPINFOEXW` with `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` and `STARTF_USESTDHANDLES` with null std handles (so the child never writes to the host's own redirected stdio), `CreateProcessW` with `EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED`, assignment to a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` job before `ResumeThread`, explicit environment block and cwd, `bInheritHandles = FALSE`. Kill = `TerminateJobObject`; exit seen = `ClosePseudoConsole` so the output pipe reaches EOF; resize = `ResizePseudoConsole`. Command line built with MSVC argv quoting.
6. **Programs on Windows.** Claude: `crate::process::resolve_program` (npm shim -> package `claude.exe`, native installer folder). ACP: `process::resolve_launch` (npm shim -> native `.exe` or `node.exe` + script). A program that is still `.cmd`/`.bat` is refused (no `cmd.exe`, no shell parsing of agent-provided arguments).
7. **Enablement.** Claude `can_authenticate: cfg!(any(unix, windows))`; ACP keeps `terminal` methods on `any(unix, windows)`.
8. **Probe text.** Unauthenticated: `Claude Code is not signed in for GOAT. Sign in from Settings > Providers > Claude.`; when the instance sets `CLAUDE_CONFIG_DIR`, add `GOAT keeps this sign-in in <dir>, separate from the \`claude\` command in your own terminal.`
9. **UI.** Terminal step with `authorizationUrl`: browser heading, primary "Open browser" + "Copy sign-in link", then the transcript and the masked paste field labelled "If the page shows a code, paste it here." Without a URL the terminal step renders as before.

## Known limits

- Windows echo: ConPTY gives the child a console in cooked mode; Claude Code reads in raw mode (no echo). An ACP login command that reads a line in cooked mode would see its typed text echoed into the transcript; Unix turns echo off on the PTY. No supported way to change another process's console mode from outside.
- A remote viewer's browser cannot reach the host's `localhost` callback; the paste-code path covers it.

## Verification plan

- Red first: Claude flow test against the fake CLI (which now behaves like 2.1.288: OSC 8 manual link + `BROWSER` call with the localhost URL) asserts `authorization_url` is the captured localhost URL; fails on the base (`None`). Fallback test: fake skips `BROWSER` -> printed URL after the grace. URL validator unit tests (non-https, userinfo, foreign host, port, too long, ANSI-wrapped).
- Probe message test with and without `CLAUDE_CONFIG_DIR`. ACP `provider_auth_methods` keeps `terminal`.
- Windows: `#[cfg(windows)]` ConPTY tests (echo through `cmd.exe`, exit code, kill), `cargo clippy --target x86_64-pc-windows-msvc` where buildable locally, real run on a Windows x64 machine by the coordinator.
- Gates: `cargo test -p goat2-engine-claude -p goat2-engine-acp -p goat2-engine-api`, clippy `-D warnings`, `cargo check --workspace --tests`, `cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`, `python3 scripts/check-layers.py --manifests`, web typecheck + the touched web tests.


## 2026-12-08 progress

Commits on `goat2_fix_win_provider_conpty_auth` (base `dde1e28818`): red test `26abc83c74`, Claude `0dfa5644a8`, ACP `05c06faf4b`, web `3c39edcedd`, then the review-round-1 fix commit.

Plan audit (Terra xhigh), dispositions:

- Windows echo of typed secrets (P1): what the person types is masked in every published transcript with same-length `*` (`goat2_engine_api::terminal_text::TypedInput`), any length, every partial echo from its first character, in output written after it was typed.
- Remote viewer and the localhost callback (P1): the first offered link stays the one-click page; the transcript is shown without escapes and its https links are clickable, so the printed manual page plus the paste field work from another device. NOT RUN: a real cross-host sign-in.
- Windows `BROWSER` injection (P1): the PowerShell `-File` helper takes the URL as a literal `$args` string; the URL is the CLI's own percent-encoded OAuth URL, a launch that altered it fails [valid_sign_in_url] and the printed page is offered after 5 s; helper paths with shell-special characters disable the helper. NOT RUN: Claude Code's Windows build launching it.
- ConPTY lifecycle (P1): console-side pipe ends closed right after `CreatePseudoConsole`, attribute list alive until `CreateProcessW` returns, `CREATE_SUSPENDED` + kill-on-close job before `ResumeThread`, the suspended child terminated on any failure before the resume, `ClosePseudoConsole` on its own thread once the child exited or was killed.
- Captured vs printed race (P2): the first offered link never changes.
- `provider_diagnosis` still naming `claude auth login` (P2): it names the command only when the driver cannot sign in, which is now never on Unix or Windows; left as is.
- Unix temp path quoting (P2): the scripts find their folder from `$0` / `$PSScriptRoot`; no path is written into them.

Code review round 1 (Terra xhigh, BLOCK on three P1), dispositions:

1. Short or split echoes leaked: masking now covers any length and any prefix (tests in `terminal_text.rs` and `tests/auth.rs` `an_echoed_paste_is_masked_and_never_becomes_the_link`).
2. A pasted callback URL could become `authorization_url`: both drivers stop scanning output for a link once the person typed anything. The flow test covers the masking; the scan stop is shown by code (the fake exits before the 5 s grace would offer a printed link).
3. Remote flow: the manual link is clickable in the transcript (web lifecycle test).

Ratchets fixed on the way: `ProviderDetail.tsx` back under 1,000 lines (terminal transcript and input in `apps/web/src/providers/SignInTerminal.tsx`), no environment-only `Command` on Windows, ConPTY pipes under `spawn_guard::create_locked`, the fake's `BROWSER` call under `spawn_locked` with no console window.

Verification on macOS (this lane): `cargo test -p goat2-engine-claude -p goat2-engine-acp -p goat2-engine-api`, clippy `-D warnings` on those crates, `cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-web-i18n.ts`, `node scripts/check-discipline.ts`, `python3 scripts/check-layers.py --manifests`, the web provider tests and `tsc --noEmit`. Windows type-check: `cargo clippy --target x86_64-pc-windows-msvc --tests` on the three crates (C build scripts stubbed; no linking).

NOT RUN: the `#[cfg(windows)]` ConPTY tests and the Claude/ACP sign-in flow on real Windows (handed to the coordinator's Windows x64 run); a real Claude Code login end to end; a cross-host (remote viewer) sign-in.

Code review round 2 (final, Terra xhigh, BLOCK on two P1), fixed without a third round:

1. An echo split by a console line wrap or an escape sequence was not matched: `TypedInput::mask` now matches over printable characters only (escapes and control characters skipped), whole copies and an unfinished echo at the end (`an_echo_broken_by_a_wrap_or_an_escape_is_still_masked`).
2. Backspace forgot erased characters and "nothing typed" could become true again: what a line held before each backspace is kept as a value, and the typed flag never resets (`erased_characters_stay_masked_and_typing_is_never_forgotten`). The reviewer reproduced both cases on the round-1 code; the new tests use the same inputs.
