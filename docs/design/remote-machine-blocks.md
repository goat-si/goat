# Remote machine blocks: audit and plan (lane goat2_remote_provider_flows)

Audited at `3ef21db4c1` (origin/goat2). Owner rule (2026-12-07): every action a window refuses or hides because its target is another machine in the Pen 2 mesh is ALLOWED over Pen 2 by default, under the same trust as starting a thread on that machine (`PeerCapability::ControlThreads`), with the owning machine running the action and no token crossing. A block stays only when it is technically impossible, with the reason and what would make it possible. "Safer to keep local" or "not built yet" is not a reason.

Delivery: **PR 1** (this branch) lifts every Settings > Providers block (section A) and adds in-app install, update and repair with each provider's official installer. Later stacked PRs lift section B page by page (Skills & MCP, Computer use, Projects & Git, Memory & Storage, Bots & Channels, Security & System, Fleet), then C and D. Each row says which PR takes it.

How PR 1 works (rebased on #4334, which landed install, cancel and sign-out for another machine while this lane ran): `provider_install_start`, `provider_install_cancel` and `provider_auth_logout` keep #4334's route (`PeerRpcBody::UiSettings`, `ManageSettings`, `ui_remote_settings.provider_setup/1`, `host_status.remoteProviderSetup`, request keys kept per machine in the web port). This PR routes the other six steps: `provider_auth_start`, `provider_auth_respond`, `provider_auth_cancel`, `accept_acp_registry_url_auth`, `search_acp_registry`, `prepare_acp_registry_agent` take an optional `machine`; the connected host (`host_status.remoteProviderFlows`) sends them to the owner as `PeerRpcBody::UiProviderFlow` (closed allowlist, no `machine` inside, so never two hops). The owner advertises `ui_remote_panels.provider_flows/1`, requires `ControlThreads` (owner rule: the same trust as starting a thread there), scopes the request key to the sending machine (SHA-256 keyed with the owner's private salt, the L6 `peer_scoped_request_id` pattern), runs the step with its own CLI and credential store, and returns only the step state, redacted with its own secrets. An owner without the capability gets `remote_outdated` before anything is sent. The home window shows the flow from the owner's provider feed (device code, link, terminal, progress, errors) and opens links in the home browser. This PR also makes Install, Reinstall and Update CLI work at all: no driver could install before, on any machine.

What crosses Pen 2: the person's own input (an API key typed into a credentials step, terminal input) goes once from the home machine to the owner, which hands it to the provider's own credential store; it is never logged, stored on either host, or echoed back. From the owner to home only what the provider shows a person crosses (link, device code, terminal output, progress). An older owner never receives the frame.

## A. Settings > Providers (PR 1)

Before PR 1 one allowlist refused all of these for every driver (Codex, Claude, Cursor, Grok, Antigravity, OpenCode, Pi, OmO, Muse, fx, custom ACP): `apps/web/src/providers/hostProviderPort.ts:178-186` (`REMOTE_ALLOWED_PROVIDER_METHODS`, message `providers.port.remoteOnly`: "Interactive sign-in, install, and registry flows run directly on {machine}. Open GOAT on {machine} to run this step."), and the host had no `machine` field or peer route for the frames.

| Site (before) | Action | Why blocked | Verdict | Fix in PR 1 |
|---|---|---|---|---|
| `apps/web/src/providers/hostProviderPort.ts:294` | Sign in, change account | allowlist; no peer route for `provider_auth_start` | ALLOW | `machine` on the frame, `UiProviderFlow`; Codex's ChatGPT browser method (loopback) becomes its device-code method on the owner |
| same | Answer a step (code, API key, terminal input, browser consent) | same, `provider_auth_respond` | ALLOW | sent once, never logged, never echoed; refused before send to an older owner |
| same | Cancel a sign-in | same, `provider_auth_cancel` | ALLOW | routed |
| same | Sign out | same, `provider_auth_logout` | ALLOW | landed in #4334 (UiSettings) |
| same | Add another account | `set_provider_instance` was already routed; its sign-in was blocked | ALLOW | the new instance signs in through the routed sign-in |
| same | Install, repair (Reinstall), update | allowlist; and no driver could install at all (below) | ALLOW | routing landed in #4334; this PR adds the in-app installers, Update CLI, and goes straight on to sign-in after an install |
| same | Cancel an install | same | ALLOW | routing landed in #4334; the owner kills the installer's process group |
| same | ACP registry search, prepare, URL-sign-in consent | same | ALLOW | routed |
| `crates/goat2-engine-api/src/lib.rs:1387` | Install on any machine, this one included | every production `EngineFactory` keeps `can_install: false` and `install_start` unsupported; only the fake engine installs | ALLOW | `crates/goat2-host-engines/src/providers/install_recipes.rs`: recipes for codex, claudeAgent, cursor, opencode, grok, pi, omo (POSIX); `setup.canInstall` true for them |
| `apps/web/src/providers/ProviderDetail.tsx` Details | Update CLI | `server.updateProvider` unserved | ALLOW where the machine can install | Update CLI runs the installer (latest release); the disabled button stays only where nothing can install |
| `hostProviderPort.ts:42` | Remove CLI, uninstall registry binary, `providerAuth.complete` | no host command, locally or remotely | KEEP for now: no host command exists to route | building the local commands first; then they ride `UiProviderFlow` unchanged |

Provider by provider (sign-in on another machine, and install):

| Driver | Sign-in from the home window | Install (PR 1) |
|---|---|---|
| Codex | device code (`crates/goat2-engine-codex/src/auth.rs:45`, `:696`) and API key work as they are; "Sign in with ChatGPT" (`:42`) needs Codex's local login server on the owner, so the owner runs the device-code method instead | npm `@openai/codex@latest` into npm's prefix when this user can write it, else `~/.local`; needs Node.js with npm, else says so |
| Claude Code | terminal relay: `claude auth login` output and the person's pasted code (`crates/goat2-engine-claude/src/auth.rs:1-13`) | official native installer `curl -fsSL https://claude.ai/install.sh \| bash` (no Node.js) |
| Cursor | the sign-in link from the provider (no loopback) | official `curl https://cursor.com/install -fsS \| bash` (`agent`, alias `cursor-agent`) |
| Grok | API key, or the CLI's link and code (`crates/goat2-engine-acp/src/agents/grok_sign_in.rs:69-90`) | npm `@xai-official/grok` (GOAT 1 recipe) |
| Antigravity | `agy` code login: Google link, then paste the code (`crates/goat2-engine-acp/src/agents/antigravity_sign_in.rs:41`) | KEEP manual: no documented non-interactive installer for the `agy` CLI; possible once Google publishes one or GOAT pins the manifest build it already reads for updates (`crates/goat2-host-service/src/service/fleet_latest.rs`) |
| OpenCode | its own provider logins run inside OpenCode | official `curl -fsSL https://opencode.ai/install \| bash`, linked into `~/.local/bin` |
| Pi, OmO | their own `/login` inside the CLI | npm `@mariozechner/pi-coding-agent` (the package GOAT 2's fleet updater updates), npm `omo-ai` (GOAT 1 recipe) |
| Muse, fx | no sign-in in GOAT (`setup.canAuthenticate` false) | KEEP manual: no published installer found; possible once the vendor publishes one |
| custom ACP | the agent's own methods (`crates/goat2-engine-acp/src/sign_in.rs`): device code, terminal and credentials work; a browser URL with consent opens at home | `prepare_acp_registry_agent` routed |

Windows owners: no install recipe yet (the vendor scripts above are POSIX); sign-in and the registry work.

## B. Other Settings (PR 2 onward, stacked on PR 1)

Order: PR 2 Skills & MCP and Source Control (GitHub App sign-in rides the same pattern as provider sign-in), PR 3 Computer use and Devices, PR 4 Memory & Storage, PR 5 Bots & Channels, Security & System and Fleet. Each adds `machine` to the page's frames, a closed peer allowlist behind its own `ui_remote_panels.<page>/1` capability with `remote_outdated` before send, and lifts the page's notice. OS permission prompts (macOS privacy prompts, Accessibility) still need a person at that machine's screen: the page shows that one step and everything else runs from home.

| Refusal site | Surface and action | Why | Verdict and concrete fix |
|---|---|---|---|
| `apps/web/src/settings/ComputerUseRemoteNoticeCard.tsx:1` | Computer use settings | Remote scope renders notice instead of local host controls | DONE (Computer use PR, `ui_remote_settings.computer_use/1`, host status `remoteComputerUse`): `computer_use_permissions` with `machine` reads the owner's permissions, helper and readiness (`ManageSettings`); `list_computer_use_apps` and `revoke_computer_use_app` with `machine` act on the owner's threads (also `ControlThreads`). Kept at that machine's screen, impossible from home: granting OS permissions (macOS TCC prompts and System Settings panes, Windows/Linux equivalents) and revealing the helper, which are local OS dialogs; the page says where to do them. An older home host keeps the notice. |
| `apps/web/src/settings/SourceControlSettingsPage.tsx:237` | Source Control: Git CLI detection | Local detection UI withheld for remote scope | DONE (Source Control PR, `ui_remote_settings.source_control/1`, host status `remoteSourceControl`): `forge_providers` with `machine` and no thread or folder runs on the owner under `ManageSettings`; an older home host keeps the notice. |
| `apps/web/src/settings/GithubAppSignInCard.tsx:145` | GitHub App sign-in | Credentials live on target; UI deliberately hides flow | DONE (Source Control PR): `forge_github_app` gains `machine`; the owner runs the device flow and keeps the token; only the user code and verification URL come back and open in the home browser. The personal-token row stays with the forge desk's slice. |
| `apps/web/src/settings/memory/MemoryScopedView.tsx:357` | Memory files, history, manual maintenance | Remote scope only presents scoped settings | DONE (Memory PR, `ui_remote_settings.memory/1`, host status `remoteMemory`): every Settings > Memory frame (status feed, files, search, forget, history and revert, dreams, sync, compact, index, semantic, effective prompt) gains `machine` and runs on the owner (`ManageSettings` plus `ControlThreads`); the status feed is forwarded as filtered snapshots. Bot memory isolation moves with Bots & Channels. An older home host keeps the notice. |
| `apps/web/src/v1/seam/goat2/device/DeviceSettingsScreen.tsx:139` | Devices configuration | Remote target rendered as notice | DONE (Devices PR, `ui_remote_settings.devices/1`, host status `remoteDevices`): `device_settings` with `machine` runs state, refresh/retry/tool update, configure, the physical iOS list and control mode on the owner's device service (`ManageSettings`, plus `ControlThreads` for setup changes). Kept at that machine, impossible from home: connecting or pairing a device (USB cable, trust prompt on the phone, Wi-Fi pairing) and installing tool updates' OS prompts; the page hides Connect and tool updates there and says so. An older home host keeps the notice. |
| `apps/web/src/settings/settingsScope.tsx:38` | Settings > Bots & Channels (bots, Slack channel) | The page had no machine selector: it always showed the connected host's bots | DONE (Bots & Channels PR, `ui_remote_settings.bots_channels/1`, host status `remoteBots`): the page is machine-scoped; `list_bots` and `create_bot`/`update_bot`/`archive_bot`/`restore_bot`/`delete_bot`/`slack_channel` with `machine` run on the owner (`ManageSettings` plus `ControlThreads`); model pickers list that machine's providers; Slack tokens typed at home are stored only there. An older home host or an offline machine shows a notice. |
| `apps/web/src/fleet/RemoteMcpConnectBand.tsx:424` | Remote MCP Connect configuration from remote browser | Explicit remote-browser lock; this is not necessarily a mesh-machine selection | ALLOW as policy proposal: distinguish browser access from selected host, add scoped authorization and route credential changes to owner; audit security boundary before implementation. |
| `apps/web/src/settings/settingsScope.tsx:198` | Scoped settings on older connected host | Capability absent | KEEP for old host until it advertises compatible remote settings; update both hosts, do not execute locally as fallback. |
| `apps/web/src/v1/seam/goat2/SkillsMcpSettingsScreen.tsx:269` | Skills & MCP: external server and secret configuration | Remote scope replaced controls with a notice; #4369 then allowed on/off, dropped keys and removal only | DONE: #4369 (`ui_remote_settings.skills_mcp/1`) plus the MCP add/edit PR (`ui_remote_settings.mcp_edit/1`, host status `remoteMcpEdit`): `upsert_mcp_server` with `machine` runs on the owner; typed secret values cross once and are stored only there; replies show them as set or not set. |
| `apps/web/src/v1/seam/goat2/SkillsMcpSettingsScreen.tsx:728` | Skills & MCP: global skills controls | Remote scope replaces controls with notice | ALLOW: target-scope skill reads and writes, including `RemoveGlobalSkill`, and add peer operations. |

## C. Threads, composer, files, forge and new thread (after B)

| Refusal site | Surface and action | Why | Verdict and concrete fix |
|---|---|---|---|
| `apps/web/src/v1/seam/goat2/palette/addProjectTarget.ts:19` | Add project on selected remote machine | Explicit refusal in remote draft | ALLOW: machine-scope project create/browse/clone frames, add peer project operations and target-owned folder selection. |
| `apps/web/src/v1/seam/goat2/composer/useComposerTriggerSources.ts:850` | File search in remote draft | No local cwd for remote draft | ALLOW: add remote-draft machine/project scope to workspace search frames and route via panel or new peer RPC. |
| `apps/web/src/v1/seam/goat2/composer/useComposerTriggerSources.ts:851` | Skills suggestions on remote machine | No target skills source for this path | ALLOW: target skills feed and search over peer, bind composer to target. |
| `apps/web/src/v1/seam/goat2/composer/useComposerPullRequestSource.ts:295` | PR search | Missing machine reference or remote peer capability | ALLOW on capable peers: propagate machine and panel capability; KEEP refusal on older peers until upgraded. |
| `apps/web/src/v1/seam/goat2/forge/V1GitActionsControl.tsx:136` | Git controls on remote draft | Remote draft has no target context for local control | ALLOW: pass machine and project identity into panel commands; use existing `UiThreadPanel` where applicable, add draft scope where not. |
| `apps/web/src/v1/seam/goat2/forge/V1GitActionControlsParts.tsx:227` | Git action control on remote thread | Explicit `remote` disable | ALLOW: verify the particular action against remote panel stream and enable only when target supports it; add missing peer operation if needed. |
| `apps/web/src/v1/seam/goat2/terminal/projectScripts.tsx:78` | Run project scripts | Target project metadata and run handler are local only | ALLOW: fetch project scripts from owning machine and machine-scope execution with peer authorization. |
| `apps/web/src/v1/seam/components/chat/OpenInPicker.logic.ts:23` | Open remote files in an editor | Local editor list cannot directly open target filesystem path | ALLOW with remote URI/transport or a target-side editor action; do not send target paths as local files. |
| `apps/web/src/v1/seam/goat2/device/V1DeviceTab.tsx:24` | Device tab on remote thread | Tab only reaches local host | ALLOW: route device view and controls to owning host with explicit peer capability. |
| `apps/web/src/threads/ThreadMode.tsx:1056` | Model, runtime mode, queue and workspace setup on remote thread without remote commands | Capability-dependent `remoteLocked` | ALLOW where peer supports thread control; KEEP old-peer guard until upgraded. Audit individual control frames at `apps/web/src/threads/ThreadMode.tsx:1992` and `:2092`. |
| `apps/web/src/host/client.ts:2127` | Other unsupported remote thread operations | Contract operation allowlist | ALLOW per operation after adding machine field, peer handler and capability; inspect actual operation mapping rather than assuming all are unavailable. |
| `apps/web/src/host/client.ts:2088` | Remote panel against old host | Capability negotiation refuses operation before send | KEEP until both peers support required panel capability; update peer, never silently use local panel. |

## D. Phone (after C)

Phone parity for PR 1: the phone has no provider install or sign-in at all, on its own host or on another (every provider step frame is `LocalUiOnly` on phone sockets, `crates/goat2-host-ws/src/ws/phone.rs:1274`). That is a separate block, planned in this section; PR 1 keeps provider steps that name another machine `LocalUiOnly` for phones (tested in `crates/goat2-host/tests/remote_provider_flows.rs`).

Phone restrictions also apply when the paired machine is the direct host; they are a distinct policy from selecting a mesh peer. Their removal requires changes in both host policy and client permission presentation, with scoped authorization; it is not accomplished by lifting web gates alone.

| Refusal site | Surface and action | Why | Verdict and concrete fix |
|---|---|---|---|
| `crates/goat2-host-ws/src/ws/phone.rs:1274` | Provider install, auth, registry and instance changes | `LocalUiOnly` frame allowlist | ALLOW: map each provider frame to an appropriate explicit phone scope; update `packages/v1/client-runtime/src/goat2/phonePolicy.ts:92` and phone UI, plus peer routing for another machine. |
| `crates/goat2-host-ws/src/ws/phone.rs:1262` | Settings, MCP, skills deletion and secret vault CRUD | `LocalUiOnly` | ALLOW with appropriately granular authorization and secret handling; update `phonePolicy.ts:92` and `packages/v1/client-runtime/src/state/commandPermissions.ts:84`. |
| `crates/goat2-host-ws/src/ws/phone.rs:1287` | Storage cleanup, trust, computer-use resume/revoke | `LocalUiOnly` | ALLOW with explicit scoped permission and confirmation in phone; scope peer operations to target. |
| `crates/goat2-host-ws/src/ws/phone.rs:1298` | Memory maintenance and history actions | `LocalUiOnly` | ALLOW: expose scoped frames and update phone policy and `apps/mobile/src/features/settings/Goat2Memory.ts:102`. |
| `crates/goat2-host-ws/src/ws/phone.rs:1311` | Branch deletion and checkpoint revert | `LocalUiOnly` | ALLOW with authorized target-specific actions and confirmations. |
| `crates/goat2-host-ws/src/ws/phone.rs:1315` | Scheduled task create/delete and full edit | Policy allows only enabled toggle (`:1130`) | ALLOW: authorize full create/update/delete frames and update `packages/v1/client-runtime/src/goat2/scheduledTasksMethods.ts:60` and phone controls. |
| `crates/goat2-host-ws/src/ws/phone.rs:1320` | Permanent bot delete | Explicit local UI policy | ALLOW with delete scope and confirmation; archive/restore are already permitted. |
| `crates/goat2-host-ws/src/ws/phone.rs:1324` | SSH setup, fleet changes, clone, OpenCodex sync and PR linking | Explicit local UI policy | ALLOW where target host can perform the operation: add scoped phone permissions and appropriate target routing; host key verification needs a trustworthy phone confirmation flow. |
| `crates/goat2-host-ws/src/ws/phone.rs:1340` | GitHub App sign-in | Forge credentials local UI only | ALLOW: authorize `ForgeGithubApp`, safely relay browser/code interaction and update phone policy. |
| `crates/goat2-host-ws/src/ws/phone.rs:1361` | Slack configure and disconnect | Token-carrying operations restricted; reads and selected actions allowed | ALLOW with secret-safe scoped requests; update `apps/mobile/src/features/settings/useMobileSlackChannel.ts:117` and phone presentation. |
| `crates/goat2-host-ws/src/ws/phone.rs:1245` | Desktop screen relay and pairing administration | Explicit local policy, pairing involves invite secrets | ALLOW only after authenticated, scoped screen/pairing transport and verified user interaction are designed; local OS approvals cannot be bypassed. |
| `apps/mobile/src/connection/platform.ts:367` | SSH environments | Mobile platform explicitly reports desktop-only | ALLOW after implementing mobile SSH onboarding and secure host-key verification; distinct from existing paired Pen routing. |
| `crates/goat2-host-ws/src/ws/phone.rs:1232` | Provider and settings feeds for another machine | `SubscribeProviders`, `RefreshProviders` and `SubscribeSettings` explicitly refuse `machine: Some(_)`, while local reads are allowed | ALLOW: authorize peer reads from phones and propagate the machine through existing `UiSettings`; retain target authorization and capability checks. |
| `crates/goat2-host-ws/src/ws/phone.rs:1258` | Phone pairing administration, machine enable/retry, native icon URL, client settings and keybindings | Explicit `LocalUiOnly` variants | ALLOW for operations with an applicable target: design scoped phone authorization, target forwarding and presentation; keyboard shortcuts on a phone require a meaningful client implementation. |
| `crates/goat2-host-ws/src/ws/phone.rs:1327` | Identity, tailnet discovery, code joining and LAN lease | Explicit `LocalUiOnly` variants | ALLOW: relay target-owned discovery and joining with authorized responses and pairing confirmation. |

## GOAT 1 reference

GOAT 1 installed and signed in CLIs on other machines through provider host sync, at `916b5ccc1b2`:

* `apps/server/src/provider/ProviderHostSyncRecipes.ts:67` recipes per driver: npm packages for Codex, Claude, Grok, OpenCode, OmO and Pi, a SHA-256 pinned release for Cursor (:76-120); `:198` `installCommand`; `:166` `describeInstallFailure` (the raw installer output never leaves the host; GOAT 2 keeps this rule); `:72` Codex's device login `codex login --device-auth` relayed as a device code (`:246` `parseDeviceLogin`).
* `apps/server/src/provider/ProviderHostSync.ts:384`, `:810-843` run a sync on a remote host and cancel it there.
* `apps/server/src/provider/AntigravityAuth.ts:315` asks a remote person to paste the redirect URL; `apps/server/src/provider/CodexChatGptAuth.ts:430-504` had a client callback mode for Codex's loopback.

GOAT 2 differs in one place: for Claude Code, Cursor and OpenCode it runs the vendor's documented installer script (owner: "use each provider's official installer path"), where GOAT 1 refused to pipe vendor scripts and used npm or a pinned artifact.

## Verification (PR 1)

Commands and results are in `docs/design/devlog/2026-12-07-remote-provider-flows.md`. Rows in B, C and D are grouped and come from reading the code at `3ef21db4c1`; each later PR re-reads its rows before it builds.
