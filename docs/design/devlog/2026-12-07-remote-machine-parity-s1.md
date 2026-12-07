# Remote machine parity over Pen 2, slice 1 (lane R2-REMOTE-PARITY-1)

## Goal

Owner rule #7 (AGENTS.md "Remote machines", 2026-12-07): everything a person can do for this machine from the GOAT
window also works for any mesh machine from the home window, over Pen 2, under the same trust as starting a thread
there; local-only only when technically impossible, with the reason next to the guard. This entry audits Settings
and host forwarding against that rule and delivers the cleanest high-impact gap as slice 1.

Baseline: origin/goat2 `b27d10f419` (2026-12-07).

## Phase P: audit

How remote Settings work today: the Settings scope picker (`apps/web/src/settings/settingsScope.tsx`) chooses a
machine; Providers and General mount `RemoteProvidersScope` / scoped settings, which send frames carrying
`machine`. The UI socket intercepts them (`crates/goat2-host-ws/src/ws/remote_settings.rs` `handle_ui_frame`) and
forwards them as `PeerRpcBody::UiSettings` (`crates/goat2-host-peer/src/rpc.rs`) to a full peer holding
`PeerCapability::ManageSettings`; the target runs them as its own commands
(`crates/goat2-host-core/src/ws/remote_settings.rs` `execute_peer_settings_frame`). The peer allowlist is closed
(`crates/goat2-host-peer/src/remote_settings.rs` `ALLOWED_SETTINGS_TYPES`). Phones are refused for every
provider and settings write (`crates/goat2-host-ws/src/ws/phone.rs`, provider install/auth arms).

### Already working remotely over Pen 2

| Capability | Evidence |
|---|---|
| Read and write host settings (General, Worktrees, Source Control defaults, Memory settings block) | `subscribe_settings` / `update_settings` in `ALLOWED_SETTINGS_TYPES`; `apps/web/src/settings/scopedHostSettings.ts` |
| Provider list, live feed (incl. each entry's `install` and `authFlow` progress), refresh, models refresh | `subscribe_providers` stream on `/mesh/panel_stream`, `refresh_providers`; `apps/web/src/host/remoteSettingsFeeds.ts` |
| Add, edit (config, env names, binary path), enable/disable, delete provider instances (extra accounts) | `set_provider_instance`, `delete_provider_instance`, `UiPatchProviderInstance` |
| MCP `environment.settings_*`, and `provider.set_enabled` / `update` / `set_default` / `check` with `host` (other `provider.*` tools are local only) | `crates/goat2-host-core/src/control/remote_settings.rs` `resolve_target`, `control/provider.rs` |
| GOAT and provider CLI update check/apply across the fleet | `FleetUpdateCheck` / `FleetUpdateApply` (`hosts`), `MESH_CAP_REMOTE_UPDATE` |
| Remote panels (files, terminal, git), worktrees, skills, previews | `MESH_CAP_UI_REMOTE_PANELS`, `MESH_CAP_UI_REMOVE_WORKTREE`, `MESH_CAP_UI_REMOTE_SKILLS` |

### Missing or falsely local-only (can be wired over Pen 2)

| Gap | Today | Evidence |
|---|---|---|
| **Provider install, reinstall (update/repair) and cancel** on a remote machine | Buttons show on Settings > Providers for the remote machine; each fails with "Interactive sign-in, install, and registry flows run directly on {machine}" | `apps/web/src/providers/hostProviderPort.ts` `REMOTE_ALLOWED_PROVIDER_METHODS` (refresh/set/delete only); `ProviderDetail.tsx` install/cancel/reinstall; frames `ProviderInstallStart`/`ProviderInstallCancel` carry no `machine` (`crates/goat2-contracts/src/subscribe.rs`) |
| **Provider sign-out** on a remote machine | Same refusal | `ProviderDetail.tsx` `providerAuth.logout`; `ProviderAuthLogout` has no `machine` |
| ACP registry search / prepare / URL-auth accept on a remote machine | Same refusal | `SearchAcpRegistry`, `PrepareAcpRegistryAgent`, `AcceptAcpRegistryUrlAuth` have no `machine` |

Not a remote gap, a gap on every machine: no shipping driver installs, updates or repairs its CLI. Every real engine
reports `setup.canInstall: false` and only the test engine implements `install_start`; none implements
`install_cancel` (`crates/goat2-engine-api/src/lib.rs` defaults to Unsupported). GOAT 1 had real install
operations (`apps/server/src/ws.ts:2347-2350` at origin/dev `905c3e48af`). This needs its own lane; slice 1 only makes the remote
path forward exactly what the local one does, so the install controls (shown only when `canInstall`) work on a
remote machine the day a driver supports them.
| Provider sign-in by device code or a verification URL the person opens anywhere | Same refusal | `ProviderAuthStart`/`ProviderAuthCancel` have no `machine`; progress already rides `authFlow` in the remote feed |
| MCP servers, global skills, storage cleanup on a remote machine | Local only | `UpsertMcpServer`, `RemoveMcpServer`, `RemoveGlobalSkill`, `RunStorageCleanup` (no `machine`) |
| Settings pages pinned to this machine that hold per-machine host state (Projects, Routines, Permissions, Notifications) | Scope picker hidden | `SETTINGS_DEVICE_ONLY_PATHS` in `settingsScope.tsx` |

### Technically local-only (reason)

| Item | Reason |
|---|---|
| Provider sign-in that ends in a browser redirect to the target's loopback port (Codex ChatGPT login, Claude OAuth) | Not wired today: the callback lands on `localhost` of the machine whose browser opens the URL (the home machine), so the target's listener never sees it. A relay of that callback over Pen 2 may be possible, but it carries an authorization code, so it waits for a per-protocol trust review; until then it is classified local-only with this reason. Device-code methods are wireable; paste-code methods carry a credential (next row). |
| Typing an API key or secret value for a remote machine | AGENTS.md: "credentials and tokens never cross Pen 2". `ProviderAuthRespond` and secret vault writes carry the value; they stay on the owning machine until a sealed, target-encrypted handoff exists. |
| Computer use permissions (Accessibility, Screen Recording, Automation) | macOS TCC prompts appear only in the target's own GUI session and need a person there (`ComputerUseRemoteNoticeCard.tsx`). |
| Appearance, keybindings, voice, snap shot, account (this device) | Device settings of the window itself, not of a machine (`SETTINGS_DEVICE_ONLY_PATHS`). |

Known deviation on the base (not widened here): `set_provider_instance` already forwards provider environment
values over Pen 2 (`environment` in `crates/goat2-contracts/src/subscribe.rs` `SetProviderInstance`, sent by
`apps/web/src/providers/hostProviderPort.ts` on a remote target). That contradicts "credentials and tokens never
cross Pen 2" for sensitive variables; recorded as a follow-up for a sealed handoff.

## Phase A: chosen slice

Slice 1: provider sign-out on a remote machine from the home window, with provider install, reinstall and cancel
forwarded the same way so remote matches local. Sign-out works with every shipping driver (Codex, Claude, ACP,
SDK helpers implement `auth_logout`); install works only once a driver implements it (see above). It is
self-contained (three frames, all non-secret) and the progress UI already works because the remote providers feed
carries `install` and `authFlow`. Sign-in, registry and MCP/skills are later slices.

Plan:

1. Contracts: optional `machine` (closed `MachineRef`) on `ProviderInstallStart`, `ProviderInstallCancel`,
   `ProviderAuthLogout`; regenerate TS.
2. Peer: `MESH_CAP_UI_REMOTE_PROVIDER_SETUP` (`ui_remote_settings.provider_setup/1`) advertised; the three types
   join the closed `UiSettings` allowlist, `settings_machine` / `clear_settings_machine`, and are mutating
   (a dropped stream after send reports `unknown_outcome`). Same `ManageSettings` (full peer) gate; phones stay refused.
3. Sender: a peer without the new capability answers `remote_outdated` before anything is sent (older peers decode
   the allowlist closed and would fail the whole request).
4. Target: `execute_peer_settings_frame` runs the three frames as its own commands and redacts the reply.
5. UI socket: `handle_ui_frame` forwards the three as unary remote commands.
6. Web: `REMOTE_ALLOWED_PROVIDER_METHODS` adds `providerInstall.start`, `providerInstall.cancel`,
   `providerAuth.logout`; the remote refusal text names only sign-in and registry (9 locales).
7. Tests (red first): peer allowlist unit tests; host e2e over two real hosts (install start/cancel/logout reach the
   target only, outdated peer -> `remote_outdated`, phone refused); web port test that the remote port sends
   `machine` for these methods.

Terra xhigh plan audit (APPROVE-WITH-CHANGES, [thread](goat-thread://v1/thr_cecde5cde3114b77ba67bcaba50780b0)) and
how each finding was handled:

- P1 retry after `unknown_outcome` used a new request key and could reinstall: the port now sends one
  `clientRequestId` per call and, for a remote target, asks once more with the same key on `unknown_outcome`; the
  target's request dedupe answers what it already did.
- P1 `set_provider_instance` already sends environment values over Pen 2: pre-existing, not widened by this slice;
  recorded above as a known deviation.
- P2 short secrets in replies: provider setup replies also pass the target's `PeerSecretFilter` over every string.
- P2 MCP inventory and P2 loopback wording: corrected in the tables above.

`origin/goat2` `b27d10f419` did not compile `goat2-host-core` (one call of `preparation_failure_summary` missed its
`reason` argument); this lane fixed it locally, and the same fix landed upstream in `9aa117b975` (#4328), so the
branch, rebased onto that, no longer carries it.

Terra xhigh code review round 1 (REQUEST-CHANGES on `18bf170b46`) and the fixes:

- P1 a newer web app on an older home host: `ClientFrame` ignores unknown fields, so an older home would sign out
  or install on itself. The home host now advertises `host_status.remoteProviderSetup`, and the client refuses the
  three frames for another machine without it (`apps/web/src/host/client.ts` `REMOTE_PROVIDER_SETUP_COMMAND_TYPES`).
- P1 install and cancel are unwired in every shipping driver: the claim is narrowed (above); the two-host cancel test
  now asserts the target's own refusal, equal to a local cancel there.
- P1 timeouts and lost connections (`code: unknown_outcome`, reason `no_answer` / `disconnected`): the port retries
  on the code, and a setup action whose outcome is still unknown keeps its request key for the next try until the
  target answers definitely; covered with a real `HostClient` (timeout twice, reconnect).
- P2 `remoteSettingsFeeds.test.ts` still expected install to refuse: updated to the capability gate.
- P2 error details: the target's short-secret filter now runs over error details too.

Terra round 2 (REQUEST-CHANGES on `9b7ad1bd09`, last allowed round) and the fixes, not re-reviewed by Terra:

- P1 the kept key lived in one provider port, which closes with the page, a machine switch or the target going
  offline: keys now live per `HostClient`, machine and action (`pendingSetupKeys` in `hostProviderPort.ts`), are
  reserved before the command leaves and are released only by an answer from the target.
- P1 a refusal made before sending (`remote_outdated`, `remote_unreachable`, `identity_changed`, timeouts,
  disconnects) released the key: such refusals now leave it held.
- P2 the screenshot waiver overstated install: corrected below.
- Regressions (red on `9b7ad1bd09`, green now): an unknown sign-out keeps its key across a closed and reopened port,
  and across a `remote_outdated` refusal until the host forwards again.

## Verification

Red first: with the three allowlist entries and the capability check removed, the three new two-host tests and the
allowlist unit test fail; the web port tests fail without the port change; without the client's
`remoteProviderSetup` gate the real-client test fails (the frame is sent to an older home host); the two round-2
regressions fail on `9b7ad1bd09`. Green on the branch, rebased onto `origin/goat2` `9aa117b975`:

- `cargo test -p goat2-host --test remote_settings`: 13 passed (3 new: install on target with live progress home and
  cancel answered by the target, sign-out only on target with worker/voter/phone denied and phone policy,
  `remote_outdated` without the capability; host status advertises `remoteProviderSetup`).
- `cargo test -p goat2-host-peer --lib`: 34 passed (6 remote settings).
- `cargo test -p goat2-contracts`: all passed (TS and schema regenerated).
- `vitest src/providers/ src/host/remoteSettingsFeeds.test.ts`: 176 passed (3 new in
  `hostProviderPort.remote.test.ts`, 5 new real-client tests); `apps/web` typecheck ok.
- `cargo clippy --tests -D warnings` and `cargo fmt --check` on the five touched crates: ok.
- `check:i18n` ok (9 locales); `check-layers` ok; `check-discipline` 0 findings.
- `check:ratchets`: pass (`rust-file-lines-over-1000` 249/250; this branch adds no file over 1000 lines).

NOT RUN: full `cargo test --workspace`, Windows/Linux hosts, Playwright e2e, a live two-machine Pen 2 run.
ui-screenshot-waived: the visible change is that the existing Sign out button works on a remote machine; the install
controls stay hidden there as they are locally (no shipping driver reports `canInstall`). No layout changes.
