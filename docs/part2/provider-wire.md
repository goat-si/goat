# P2-M proposal: provider commands on the host wire (additive, v1 names and shapes)

Status (2027-01-02): shipped. `crates/goat2-contracts/src/provider.rs` and
`crates/goat2-contracts/src/subscribe/client_frame_providers.rs` hold the current types, with fields and frames added since.

From goat2_providers_ui thread mcp:28f74b44-8da9-4850-904d-47f6dd9311e0. v1 ref goat 916b5ccc1b2. Every shape below is a v1
contract (packages/contracts/src/{rpc.ts,server.ts,providerSetup.ts,acpRegistry.ts}); the UI side lifts v1 components
byte-identical, so the closer the wire stays to v1 the smaller the UI seam.

## Subscription
- ClientFrame subscribe_providers {subId}
- HostFrame providers {subId, providers: ServerProviderEntry[]}  (full list on subscribe and on every change; the
  built-in driver kinds + added ACP registry agents; small enough to resend whole. Retired providers, Cursor and
  Gemini CLI, are never listed)
- ServerProviderEntry = v1 ServerProvider subset: {instanceId, driver (ProviderDriverKind string), displayName?,
  accountName? (what the sign-in says the account is, shown while it has no displayName; computed by the host, never sent back), enabled,
  acpAgentId?, setup?: {canAuthenticate, canInstall, documentationUrl?}, capabilities: ProviderCapabilities,
  probe: ProviderProbeResult (lane C, probe.rs), workspaceSnapshots?: ServerProviderWorkspaceSnapshot[],
  catalogDigest?: string, authFlow?: ProviderAuthState, install?: ProviderInstallState}

`probe.slashCommands` and `probe.skills` are optional machine inventories; absence is compatible with older hosts.
Each workspace snapshot carries `cwd`, `checkedAt`, `slashCommands`, `skills`, and optional
`slashCommandsPending`. The host retains up to 16 snapshots per instance and resolves inherited inventories
against the current machine probe. `catalogDigest` is an opaque digest of the machine inventories and
cwd-scoped live inventories.
ACP live command updates replace the inventory for the producing session's host-resolved cwd, including
explicit empty updates. The machine probe stays separate; concurrent sessions in different worktrees
cannot replace each other's inventories. Live updates survive ordinary probes, while settings changes or
sign-out discard them and reject updates from sessions started under the previous settings epoch. GOAT 1
applies live ACP commands per instance (`driverSnapshots.ts:98-105` at `916b5ccc1b2`); this cwd isolation
deliberately follows GOAT 2's resolved-worktree rule.

## Commands (ClientFrame, answered by command_result)
| GOAT 2 frame | v1 method | payload | result value |
|---|---|---|---|
| refresh_providers | server.refreshProviders | {instanceId?, cwd?, refreshModels?} | none; the refreshed list reaches every providers subscription of the connection before this command_result (at most 10 s; a machine check still running then shows "The status check timed out." and updates later). A cwd requires an instanceId and requests that workspace's inventory. Before the host has published any list, if a provider settings save holds the host's provider state, the answer waits for it up to 30 s and then fails with not_available "Provider settings are being saved. Try again in a moment." |
| provider_install_start | providerInstall.start | {instanceId} | ProviderInstallState |
| provider_install_cancel | providerInstall.cancel | {instanceId, operationId} | ProviderInstallState |
| provider_install_remove | providerInstall.remove | {instanceId} | ProviderInstallState (idle). Only a CLI this host installed itself with its npm recipe and still finds in the recorded prefix (`install.canRemove`); refused for a program set in Details, during an install, and for vendor-script installs |
| update_provider | server.updateProvider | {instanceId} | ProviderInstallState: the vendor installer of an installed CLI (it takes the latest release); progress on the providers feed. The Web answers v1 with {providers}. No recipe: not_available "This provider does not support one-click updates." |
| provider_auth_start | providerAuth.start | {instanceId, methodId?} | ProviderAuthState (authorizationUrl = the AuthRequired url) |
| provider_auth_cancel | providerAuth.cancel | {instanceId, flowId} | ProviderAuthState |
| provider_auth_complete | providerAuth.complete | {instanceId, flowId, callbackUrl} | ProviderAuthState. For a browser interaction with `acceptsCallback`: the address the browser came back to, sent once to the provider's own loopback login server (Codex ChatGPT). Holds the sign-in code: never logged or kept (dedupe keeps a digest) |
| provider_auth_logout | providerAuth.logout | {instanceId} | ProviderAuthState |
| accept_acp_registry_url_auth | server.acceptAcpRegistryUrlAuth | {instanceId, elicitationId} | {accepted} |
| search_acp_registry | server.searchAcpRegistry | {query, limit?} | AcpRegistrySearchResult {agents[]} |
| prepare_acp_registry_agent | server.prepareAcpRegistryAgent | {agentId} | AcpRegistryPrepareResult |
| uninstall_acp_registry_managed_binary | server.uninstallAcpRegistryManagedBinary | {agentId} | {registryUninstall: {agentId, removed}}; kept (removed false) while an instance uses the agent or it was prepared in the last 30 s. The Web sends it after deleting a registry agent (GOAT 1) |
| set_provider_instance | settings providerInstances upsert (v1 updateSettings) | {instanceId, driver, acpAgentId?, enabled, displayName?, config?, environment?, createOnly?} | none. With `createOnly` a taken id (in any letter case) is refused as `conflict` / `instance_exists`; without it the instance is changed |

EngineEvent::AuthRequired{url} during a run maps to probe.auth.action (AcpRegistryUrlAuthAction) on the entry, so the
settings card and the inbox show the same URL. Model change stays change_thread (already on the wire); bot model =
change_thread on the bot's thread.

## Types added in goat2-contracts (lane C)
ProviderAuthState, ProviderAuthMethod (subset), ProviderInstallState, AcpRegistrySearchAgent, AcpRegistrySearchResult,
AcpRegistryPrepareResult, ServerProviderEntry; frames above. All additive.

