# ADE P1: OpenSSH `-sk`/`SSH_ASKPASS`, Windows `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, and Web CSP Hardening

## Goal

Land three disjoint P1 security and cross-platform reliability fixes on `origin/goat2`:

1. **OpenSSH `-sk` hardware-key & `SSH_ASKPASS` support (`crates/goat2-host-service/src/ssh/`):** Allow FIDO2/U2F (`-sk`) keys and configured `SSH_ASKPASS` helpers to authenticate cleanly when explicitly opted in, while preserving strictly fail-closed `BatchMode=yes` + `StrictHostKeyChecking=yes` + scrubbed `SSH_ASKPASS` defaults for non-interactive probes and background transports.
2. **Windows `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` handle-inheritance hygiene (`crates/goat2-host-kit/`):** Provide a `#[cfg(windows)]`-gated child-process spawn helper using `STARTUPINFOEXW` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` (strictly limiting inherited handles to the child's explicit stdin/stdout/stderr) wired into the shared `process_bg` host helper with zero new crates in `Cargo.lock` and zero lines added to the `goat2-host` facade.
3. **Strict Web CSP hardening (`apps/web/index.html`):** Tighten overly broad bare `http:` sources in `frame-src`, `media-src`, and `img-src` to loopback (`http://127.0.0.1:* http://localhost:*`) alongside `'self' blob: [data:] https:`, add `script-src-attr 'none'` and `manifest-src 'self'`, and harden Vite dev inline-script hash injection in `apps/web/vite.config.ts` so `script-src-attr` cannot hijack `script-src` hash insertion while keeping Vite dev, hosted web, Electron desktop CSP tests, WASM/workers, and sandboxed shells intact.

## Baseline & Audit Evidence

- **Baseline commit:** `origin/goat2` @ `a468adbc3` (2026-12-20).
- **Observed source findings:**
  - `crates/goat2-host-service/src/ssh/host_key.rs:163` hardcoded `BatchMode=yes` in `PROBE_FLOOR` across `check_sign_in`, `jump_options`, and `connect.rs:769`, and `crates/goat2-host-service/src/ssh/host_prepare.rs:248,279` hardcoded `BatchMode=yes` / `-B` unconditionally in `ProcessSshTransport::exec_args` and `scp_args`, preventing `-sk` hardware-key PIN/touch and `SSH_ASKPASS` prompts even when explicitly opted in.
  - `crates/goat2-host-kit/src/` lacked a shared `STARTUPINFOEXW` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` child-process spawn helper to isolate child stdio handles on Windows from unrelated parent handles.
  - `apps/web/index.html:12` permitted bare remote cleartext `http:` in `frame-src`, `media-src`, and `img-src`, omitted `script-src-attr 'none'` and `manifest-src 'self'`, and `apps/web/vite.config.ts:66` used a greedy `\bscript-src\b` regex that would have matched `script-src-attr` once added.
- **Independent A-Gate review (`thr_d0e6f3644126a2f5c57912981a02d666`, 2026-12-20):** Surfaced 6 P1 pre-build items (preserving `SSH_ASKPASS` env when `ProxyCommand` jump hops authenticate during `BatchMode=yes` final-hop probes; quoting `SecurityKeyProvider="{path}"` while allowing internal spaces and rejecting control/`"`/`%`/trailing `\`; respecting `OS-CREDS` by keeping `Default` = `BatchOnly`; setting `STARTUPINFOW.cb` and clearing `STARTF_USESTDHANDLES` when handle list is empty; supporting Windows `=C:` drive-cwd keys and `[0, 0]` empty Unicode env blocks; dropping child-side `HANDLE_FLAG_INHERIT` handles inside `spawn_locked` and opening `\\.\NUL` with `FILE_SHARE_READ | FILE_SHARE_WRITE`). All resolved prior to build.
- **Independent C-Gate review (`thr_003430b1418d2e430f7ffc5a26b8e448`, 2026-12-20):**
  - Round 1 blocked on 3 P1 findings in `win_handle_list.rs` (UTF-8 char-boundary panic on `key[1..]`, `&[usize]` -> `*mut` aliasing UB in `ProcThreadAttributeList::new_handle_list`, missing `.bat`/`.cmd` BatBadBut rejection) and 2 P2 notes (`should_use_askpass_env` scanning past `--`; mutually exclusive Windows console creation flags).
  - Fixed in `eae2568ca` and re-reviewed in Round 2 (`continueFrom: thr_003430b1418d2e430f7ffc5a26b8e448`): **APPROVE**.

## Decisions

1. **Opt-in `SshAuthMode` with `BatchOnly` default (`OS-CREDS`):** Kept `SshAuthMode::default()` = `BatchOnly` so background probes, `fleet_updater`, and default runners remain strictly fail-closed (`BatchMode=yes`, `SSH_ASKPASS=""`, `SSH_ASKPASS_REQUIRE=never`), while explicit opt-in (`SshAuthMode::askpass`, `askpass_with_sk_provider`, `from_env` / `from_env_lookup`) unlocks `-sk` and `SSH_ASKPASS` with `BatchMode=no`, `PasswordAuthentication=no`, `KbdInteractiveAuthentication=no`, `NumberOfPasswordPrompts=0`, `SSH_ASKPASS_REQUIRE=force`, and `StrictHostKeyChecking=yes`.
2. **Zero-new-crate Win32 handle list in `goat2-host-kit`:** Enabled only the existing `Win32_System_Pipes` feature on `windows-sys 0.61.2` in `crates/goat2-host-kit/Cargo.toml` (already present in `Cargo.lock`), added `crates/goat2-host-kit/src/win_handle_list.rs` (880 lines, tests in `win_handle_list_tests.rs`), and re-exported `spawn_isolated_stdio_child` from `crates/goat2-host-kit/src/process_bg.rs` without touching `crates/goat2-host/`.
3. **CSP3-valid loopback tightening without `[::1]` or WebKit `child-src` conflicts:** Tightened `frame-src`, `media-src`, and `img-src` in `apps/web/index.html` to `'self' blob: [data:] https: http://127.0.0.1:* http://localhost:*`, added `script-src-attr 'none'` and `manifest-src 'self'`, avoided invalid CSP3 `[::1]` host-source syntax and meta `frame-ancestors`, and replaced the greedy regex in `apps/web/vite.config.ts` with directive-level splitting (`injectDevCspScriptHashes`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/ade-ssh-askpass-win-handle-list-web-csp` | `thr_15ff595d05f6b5ee880e15d2ad3549f9` | OpenSSH `-sk`/`SSH_ASKPASS`, Windows `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, Web CSP hardening | `ebdd9c096` -> `cd8453fce` -> `ed70e9f68` -> `eae2568ca` + devlog commit (2026-12-20) |

## Verification Proofs

Observed on `fix/ade-ssh-askpass-win-handle-list-web-csp` (`eae2568ca`, 2026-12-20):

- `cargo fmt --check` -> PASS (exit 0)
- `cargo clippy --locked -p goat2-host-kit -p goat2-host-service --all-targets -- -D warnings` -> PASS (0 warnings, exit 0)
- `cargo test --locked -p goat2-host-kit win_handle_list::tests` -> PASS (7 passed, 0 failed)
- `cargo test --locked -p goat2-host-kit process_bg::tests` -> PASS (5 passed, 0 failed)
- `cargo test --locked -p goat2-host-service ssh::host_key::tests` -> PASS (18 passed, 0 failed)
- `cargo test --locked -p goat2-host-service ssh::connect::tests` -> PASS (22 passed, 0 failed)
- `cargo test --locked -p goat2-host-service ssh::host_prepare::tests` -> PASS (32 passed, 0 failed)
- `rustc --edition=2024 --crate-type=lib --emit=metadata --target x86_64-pc-windows-msvc --extern windows_sys=<0.61.2 rmeta> -D warnings` on `crates/goat2-host-kit/src/win_handle_list.rs` -> PASS (`WINDOWS_TYPECHECK_OK`, 0 warnings)
- `pnpm --filter @goat2/web exec vitest run src/lib/webCsp.test.ts src/hosted/HostedSecurity.test.ts src/components/RootErrorBoundary.test.tsx src/app/bootScreen.test.tsx` -> PASS (25 passed, 0 failed)
- `pnpm --filter @goat2/web exec vitest run src/artifacts/artifactShell.test.ts src/components/chat/__tests__/liveVisualShell.test.ts src/components/chat/__tests__/visualizeSecurity.test.ts` -> PASS (61 passed, 0 failed)
- `node --test apps/desktop/src/electron/ElectronProtocol.test.ts` -> PASS (6 passed, 0 failed)
- `python3 scripts/check-frontend-layers.py` -> PASS (0 new violations)
- `pnpm check:ratchets` -> PASS (0 regressions; `rust-file-lines-over-1000`: 133/134; `Cargo.lock`: +0 crates; `crates/goat2-host/`: +0L)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`)

`NOT RUN:` Live Windows runtime execution of `spawn_with_explicit_handles` and full `cargo check --target x86_64-pc-windows-msvc` of `ring` C sources (no MSVC/Windows SDK C compiler on this Linux host); live hardware FIDO2 `-sk` security key touch test; full-workspace 10k-test sweeps (per focused local test directive; covered by PR CI).

## Open Gaps

1. **Windows CI execution (P2):** Run the Windows GitHub Actions lane on PR merge to exercise `spawn_with_explicit_handles` and `goat2-host-kit` on native Windows.
2. **UI/CLI opt-in wiring for `SshAuthMode::from_env()` (P2):** Follow-up slice can wire explicit user-initiated `ssh_connect` / `ssh_host_prepare` flows to opt into `SshAuthMode::from_env()` when the person enables hardware-key / askpass auth in settings, keeping background `fleet_updater` strictly `BatchOnly`.
