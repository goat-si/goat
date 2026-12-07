## Summary

With Settings scoped to another machine ("Applying settings on macbookpro2"), Sign in, Change account, Add another account and the ACP registry said "Interactive sign-in and registry flows run directly on macbookpro2. Open GOAT on macbookpro2 to run this step." Install and Reinstall routed (#4334) but did nothing: no provider could install in-app on any machine. After this PR, every Settings > Providers step works from the home window for any machine in the mesh. The owning machine runs it with its own CLI, credential store and install folder; the home window shows the device code, link, terminal, progress and errors, and opens links in the home browser.

- **Sign-in and registry over Pen 2.** `provider_auth_start` / `_respond` / `_cancel`, `accept_acp_registry_url_auth`, `search_acp_registry` and `prepare_acp_registry_agent` take an optional `machine`. The home host (`host_status.remoteProviderFlows`) sends them as `PeerRpcBody::UiProviderFlow` to an owner advertising `ui_remote_panels.provider_flows/1`. The owner requires `ControlThreads` (same trust as starting a thread there) and scopes the request key per sending machine (SHA-256 keyed with the owner's private salt). It returns only the step state, redacted with its own secrets. The deserializer is a closed allowlist that refuses `machine` (never two hops) and never quotes a frame in an error. An older owner gets `remote_outdated` before anything is sent. Install, cancel and sign-out keep #4334's route (`UiSettings`, `ManageSettings`).
- **Loopback sign-in.** Codex's "Sign in with ChatGPT" needs Codex's local login server on the owner, so a remote start runs Codex's device-code method instead. Claude (terminal plus pasted code), Antigravity (Google link plus pasted code) and API-key steps work unchanged. A typed key goes once from home to the owner's provider store; it is never logged, stored on either host, or echoed.
- **In-app install, update and repair** (`crates/goat2-host-engines/src/providers/install_recipes.rs`). No production driver could install before (`install_start` was unsupported everywhere). Each recipe runs as this user, never sudo, on POSIX:
  - Codex, Grok, Pi, OmO: npm, into npm's own prefix when writable, else `~/.local`.
  - Claude Code, Cursor, OpenCode: the vendor's documented installer, downloaded whole over HTTPS and run only if the download succeeded.

  A missing prerequisite (npm, curl, bash) fails with a sentence naming it; raw installer output never leaves the host (GOAT 1 rule). Cancel and the 10-minute deadline kill the process group before it is reaped. A per-install private folder is removed however the install ends. Then the binary must be found on the PATH or in the user folders, and the provider is re-probed. Only the production host enables recipes. Antigravity, Muse and fx stay manual (no documented non-interactive installer); Windows owners have no recipe yet.
- **Web.** The remote "Open GOAT on" refusal is gone. HostClient refuses a sign-in or registry step only when the connected host lacks `remoteProviderFlows` ("Update GOAT 2 on this machine to install or sign in to providers on {machine} from here.", 9 locales). An install this window started goes straight on to sign-in. Update CLI runs the installer where the machine can install.
- **Audit.** `docs/design/remote-machine-blocks.md` lists every remote-machine block in web, phone and host with a verdict (default ALLOW over Pen 2), the PR plan for the other Settings pages (stacked follow-ups), and the GOAT 1 reference (`apps/server/src/provider/ProviderHostSyncRecipes.ts:67-140` at 916b5ccc1b2). Devlog: `docs/design/devlog/2026-12-07-remote-provider-flows.md`.

Screenshots (Settings > Providers scoped to Mac B, Chromium): branch `goat2_remote_provider_flows_evidence` at 15602d6d96, folder `remote-provider-flows/`: `1-remote-signed-out.png`, `2-remote-device-code.png`, `3-remote-not-installed.png`, `4-home-host-outdated.png`.

## Verification

- `cargo test -p goat2-host --test remote_provider_flows` (new, two hosts over a loopback Pen 2 peer router): 5/5 on a25635f0f8. It covers:
  - Sign-in started on A runs on B only, and the device code and link reach A.
  - An API key typed at A reaches only B's driver, is never echoed, and appears in no file under A's data dir.
  - Sign-out runs on B.
  - B's own key with the same id is not deduped against A's.
  - A provider missing on B installs from A, and B then reports it installed.
  - A peer without ControlThreads is refused sign-in and answer, and nothing runs.
  - An older owner gets remote_outdated, and no frame reaches it.
  - A step that reaches the host unrouted is refused, and phones keep it LocalUiOnly.
- On a9fe832364 (before the last 1-commit rebase onto #4344): `cargo test -p goat2-host-peer --features test-support`, `-p goat2-host-engines --lib providers`, `-p goat2-host-core --lib ws::remote_settings`, `-p goat2-host-ws`, `-p goat2-contracts`, `-p goat2-host --test remote_provider_flows --test remote_settings --test remote_settings_mcp --test acp_registry --test core_behaviour --test admission`: 1441 passed, 0 failed. `cargo clippy --no-deps` on the six touched crates `--all-targets -- -D warnings`: clean. `cargo fmt --all --check`: clean. `pnpm check:ratchets`: pass. On a25635f0f8: `cargo check -p goat2-host-core -p goat2-host` clean; `cargo test -p goat2-contracts --test generated` 6/6.
- `cargo test -p goat2-host-engines --lib install_recipes`: 10/10. The stderr-flood and failed-download tests fail on the pre-fix code. 50 runs under load (`RUST_TEST_THREADS=4` plus a busy loop per core) had 0 failures and left no processes or install folders behind.
- Web: `pnpm exec vitest run src/providers src/host`: 668 passed, 1 failed. The failure is `src/host/fakeHost.pullRequest.test.ts` "advertises comment deletion", which fails identically on origin/goat2 without this change. The 3 new screen tests in `ProvidersMode.remoteScope.test.tsx` fail on the base web code and pass after. `pnpm run typecheck` (apps/web): clean.
- Review: Codex gpt-6.1-terra xhigh, local, 2 rounds.
  - R1 found 2 P1 and 1 P2: the installer's stdout/stderr drain could deadlock; a failed `curl | bash` download could report success; the peer key was derivable. All fixed with red-first tests.
  - R2 found 1 P1 and 2 P2: the process group could be signalled after its leader was reaped; a killed shell left its temp script behind; a leftover reader was detached. All fixed and proven by the load run above. The R2 fixes are not re-reviewed (two-round limit).

NOT RUN: a live two-machine install and sign-in against real vendor CLIs (no second mesh machine from this VM); real vendor installers (tests never run them); Windows; the macOS desktop app; full workspace `cargo test`; full suites on the final 1-commit rebase beyond the checks listed for a25635f0f8.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed.
- [x] Security-sensitive changes (auth, secrets, sandbox/permissions, Pen 2, workflows, release) were explicitly reviewed and preserve GOAT 2's `full-access` default unless an owner decision states otherwise.
- [x] Contributor attribution (`Co-authored-by:` with GitHub-linked email) is preserved if carrying another author's work. (n/a: no carried work)

