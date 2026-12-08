# Domain 4 unwired audit: passkeys, vault, voice, terminal, artifacts, files

## Goal

List every capability in the six auxiliary domains that is implemented but has no production caller, or whose
chain to an MCP tool, WS frame, HTTP route, UI or setting is broken; then fix the most impactful finding that is
safe to fix in one PR.

## Baseline & Audit Evidence

Baseline `goat2` at `6733ec3d23` (2026-12-09). Methods (observed now):

- Unreferenced public functions: every `pub fn` in `goat2-host-secrets`, `goat2-host-speech`,
  `goat2-host-terminal`, `goat2-host-assets` and their host-core/host-ws integration files (612 functions),
  matched against call sites in all non-test Rust sources (test files and `#[cfg(test)]` modules excluded).
  Each hit was then read by hand.
- Contract surface: every `ClientFrame` variant for artifacts, terminals, workspace files, browse, secrets and
  memory files was checked for a host handler (`ClientFrame::<V>`/`Command::<V>` outside contracts) and a
  non-test sender in `apps/web`, `apps/desktop` or `apps/mobile`. All of them have both.
- HTTP: the speech router (`crates/goat2-host-speech/src/speech/relay.rs:184-208`) has six routes; each one
  has a caller in `apps/web/src/voice`, `apps/web/src/settings/VoiceSettingsPage.tsx` or the composer voice button.
- MCP: `artifact.*`, `terminal.*`, `workspace.*`, `html.*` and `secret.list` from the live catalog each
  have a dispatch arm.

### Map

| Sev | Capability | Implementation | Where the chain breaks |
|---|---|---|---|
| P1 | Managed secrets vault has no reader | `crates/goat2-host-secrets/src/vault.rs:149` (list), `:159` (create), `:212` (rotate), `:249` (revoke) | No read or resolve function exists, so no agent, MCP server, provider or fill can use a stored value; `lastUsedAt` (`crates/goat2-contracts/src/secret.rs:505`) is never written; `secret.list` only knows `mcp_server`/`provider` (`crates/goat2-host-mcp/src/mcp/control_extended.rs:243-255`). The Settings copy promises scoped agent access (`apps/web/src/i18n/translations/en/settings.secrets.json`, `safetyBody`). `docs/lanes/PART3.md:100` deferred "Vault (stage 3+)". Needs an owner design ruling. |
| P2 | Host passkey backend | `crates/goat2-host-core/src/core/host_services.rs:315` `Host::passkey_backend()`; backend `crates/goat2-host-secrets/src/passkeys.rs:1512` | Only caller is the test `crates/goat2-host-core/src/secrets.rs:22`. Desktop runs its own bridge and status IPC (`apps/desktop/src/main.ts:517-569`). Already tracked in `docs/backlog/P2.md:134` (needs signed entitlements). |
| P2 | Blocklist action kinds `BrowserAutomation`, `WebMcp` | `crates/goat2-host-secrets/src/blocked_hosts.rs:51-56`, `evaluate_url` `:280` | `SecretFill` is enforced (`crates/goat2-host-screen/src/screen/tabs/secret_fill.rs:168`) and `PasskeyAssertion` too (`passkeys.rs:1205`); the other two kinds, `enforce_url_allowed` (`:323`) and `is_blocked_host` (`:338`) have no production caller. Enforcing them would block agent navigation to identity and payment hosts: owner ruling. |
| P2 | Speech acceleration setting | `crates/goat2-host-speech/src/speech/settings.rs:9` `SpeechSettings.acceleration` | Persisted but never read: production builds the state machine with `AccelerationPreference::Cpu` (`crates/goat2-host-speech/src/speech/mod.rs:455`), `set_preference`/`reset_to_preferred` (`fallback.rs:294,304`) have no production caller, no UI sets the field, and the helper ignores the accelerator (`helper.rs:273,344`). `/api/speech/status` reports `preference: cpu` while the saved setting says `auto`. |
| P2 | `SpeechService::download_model` | `crates/goat2-host-speech/src/speech/mod.rs:701` | Test-only wrapper; production downloads go through `management.rs:220-225`, which already honours shutdown. |
| P2 | `SpeechService::detach_backend` | `crates/goat2-host-speech/src/speech/mod.rs:519` | No production caller (backend is attached once at start). |
| P2 | `TerminalService::restart_once` | `crates/goat2-host-terminal/src/terminal/service.rs:1337` | Production uses `restart_once_in_cwd`; wrapper is test-only. |
| P2 | Test seams with public visibility | `passkeys.rs:659,695,1314`, `terminal/client.rs:376`, `terminal/paths.rs:241`, `terminal/history.rs:95` (used inside its module), `html_render/mod.rs:60`, `files/watch.rs:399`, `files/search.rs:604`, `assets/uploads.rs:610,618,637` | Test or diagnostic helpers; no missing capability. |
| none | Verified wired | artifacts store switch (`crates/goat2-host-core/src/core/host_open.rs:88-92`), artifact thread detach (`thread_actions/timers.rs:63`), artifact render open (`core/commands/routing.rs:84`), app icons (`cua/desktop_apps.rs:1962`), all terminal/files/artifact/secret frames | — |

## Decisions

- 2026-12-09: an early claim that the identity/payment blocklist was unenforced for secret fills was wrong (a
  failed `grep -P` on macOS hid the caller); corrected to the P2 row above and reported to the origin.
- Neither P1 nor P2 policy rows can be fixed without an owner ruling; the Cycle 1 choice was put to the origin.
- 2026-12-09: the coordinator chose option C for Cycle 1: make the speech acceleration setting live and the
  status honest. The vault P1 and the blocklist P2 stay recorded here for an owner ruling.

## Cycle 1: speech acceleration setting

- `SpeechService::new_with_env` now applies the saved `SpeechSettings.acceleration` to the acceleration state
  machine at start, and `save_settings` applies it when the acceleration changes. A save that only changes the
  model (model select, download promotion) keeps the fallback state and crash history.
- With no GPU backend (`gpu_available = false`) the active backend stays CPU in every case; what changes is that
  `/api/speech/status` reports `accelerator.preference` as saved (`auto` by default) instead of `cpu`. The web
  Voice page reads only `activeBackend`; mobile does not read this field.
- A-Gate round 1 (plan review): PASS, no P0/P1; its P2 note (release the settings write guard before calling the
  state machine) is how the change is written.
- Red-first: `4b7c8e635c` adds three tests in `crates/goat2-host-speech/src/speech/settings.rs`; two fail on the
  baseline (`left: Cpu, right: Auto`), the model-only guard passes before and after.

## Verification

NOT RUN: builds and tests (audit phase is read-only).
