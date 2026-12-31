import { type HostStatus, type HostStatusEvent } from "../hostStatus.ts";
import { type ArtifactFeedEvent, type ArtifactsFeed } from "../artifactsFeed.ts";
import { type ArtifactRecordView } from "../artifactRecordHolds.ts";
import { type ArtifactFacetsView } from "../artifactFacets.ts";
import { type ArtifactLibraryFilter } from "../artifactLibrary.ts";
import { type ArtifactPageSource, type ArtifactWindowView } from "../artifactWindow.ts";
import type { MachineRef as ArtifactsMachineRef } from "@goat2/contracts-rs";
import type { MachineIdentity, MachineInvite, MachineJoinResult, SshConnectResult, SshForgetResult, SshHostList, TailnetPeerList, CodeJoinStarted, CodeJoinResult, CodeJoinAnswer, AccountJoinAnswer, LanConnectionsStatus } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "../wire.ts";
import type { ClientFrame, HostSettings, HostSettingsReadIssue, McpServerInput, ThreadId } from "@goat2/contracts-rs";
import type { ClientAppearanceSettings, MachineRef, NewVaultItem, ProjectId, ProjectServerAction, SecretMetadataPatch, VaultPageLogin, VaultSecretField } from "@goat2/contracts-rs";
import { FLEET_COMMAND_TIMEOUT_MS, MACHINE_COMMAND_TIMEOUT_MS, PROJECT_SERVER_COMMAND_TIMEOUT_MS, awaitHostAnswer, commandTimeoutFor, composerSkillsBody, fleetUpdateApplyBody, fleetUpdateCheckBody, forwardReadKind, openCodexSyncBody, parsedAnswer, patchMcpServerBody, rescanGlobalSkillsBody, sshHostPrepareBody, type FleetCommandType, type ForwardReadType, type RescanGlobalSkillsOptions } from "../settingsCommands.ts";
import { commandValueAnswer, parseAppearanceRead, parseAppearanceUpdate, refusedAnswer, type ValueAnswer } from "../commandAnswer.ts";
import { notifyListeners } from "../watchCommands.ts";
import { type PhonesFeed } from "../phonesFeed.ts";
import { type MemoryStatusFeed } from "../memoryFeed.ts";
import { parseComposerSkillCatalog, parseComputerUseTargets, type ComposerSkillCatalogAnswer, type ComputerUseTargetsAnswer } from "../composerCatalogRpc.ts";
import { parseFleetUpdateApplyResult, parseFleetUpdateCheckResult, parseSshHostPrepareResult, type FleetUpdateApplyAnswer, type FleetUpdateApplyInput, type FleetUpdateCheckAnswer, type FleetUpdateCheckInput, type OpenCodexSyncAnswer, type SshHostPrepareAnswer, type SshHostPrepareInput } from "../fleetUpdateRpc.ts";
import { parseOpenCodexSyncResult, type OpenCodexSyncInput } from "../openCodexSyncRpc.ts";
import { type AppearanceSettingsPatch, type AppearanceReadAnswer, type AppearanceUpdateAnswer, newId } from "../clientSharedTypes.ts";
import { HostClientState } from "./state.ts";
import { HostClientWatches } from "./watches.ts";

export type ClientSettingsPatch = {
  readonly onboardingStartedAt?: string;
  readonly onboardingCompletedAt?: string;
  readonly defaultModelSelection?: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
  } | null;
};

type ForwardReadBody =
  | CommandBody<"rescan_global_skills" | "list_desktop_apps">
  | { readonly type: "read_appearance" }
  | ({ readonly type: "update_appearance" } & AppearanceSettingsPatch)
  | { readonly type: "client_settings_get" }
  | { readonly type: "client_settings_update"; readonly patch: ClientSettingsPatch };

export abstract class HostClientSettings extends HostClientWatches {
  watchHostStatus(cb: (status: HostStatus | null, event: HostStatusEvent) => void): () => void { return this.hostStatusFeed.watch(cb); }

  remoteBotOwner(nodeId: string, botId: string) { return this.hostStatusFeed.remoteBotOwner(nodeId, botId); }

  watchLanConnections(cb: (lan: LanConnectionsStatus | null) => void): () => void {
    return this.hostStatusFeed.watch((status) => cb((status as { lanConnections?: LanConnectionsStatus } | null)?.lanConnections ?? null));
  }

  watchPhones(cb: (feed: PhonesFeed) => void): () => void {
    return this.phonesFeed.watch(cb);
  }

  watchArtifacts(cb: (feed: ArtifactsFeed) => void): () => void {
    return this.artifactsFeed.watch(cb);
  }
  holdArtifacts(machine: ArtifactsMachineRef | null): () => void {
    return this.artifactsFeed.use(machine);
  }
  holdArtifactRecord(machine: ArtifactsMachineRef | null, artifactId: string, changed: () => void): () => void {
    return this.artifactsFeed.useRecord(machine, artifactId, changed);
  }
  artifactRecord(machine: ArtifactsMachineRef | null, artifactId: string): ArtifactRecordView {
    return this.artifactsFeed.record(machine, artifactId);
  }
  holdArtifactWindow(machine: ArtifactsMachineRef | null, source: ArtifactPageSource, changed: () => void): () => void {
    return this.artifactsFeed.useWindow(machine, source, changed);
  }
  artifactWindow(machine: ArtifactsMachineRef | null, source: ArtifactPageSource): ArtifactWindowView {
    return this.artifactsFeed.window(machine, source);
  }
  loadMoreArtifacts(machine: ArtifactsMachineRef | null, source: ArtifactPageSource): void {
    this.artifactsFeed.loadMore(machine, source);
  }
  holdArtifactFacets(machine: ArtifactsMachineRef | null, filter: ArtifactLibraryFilter, changed: () => void): () => void {
    return this.artifactsFeed.useFacets(machine, filter, changed);
  }
  artifactFacets(machine: ArtifactsMachineRef | null, filter: ArtifactLibraryFilter): ArtifactFacetsView {
    return this.artifactsFeed.facets(machine, filter);
  }
  watchArtifactUpdates(machine: ArtifactsMachineRef | null, listener: (event: ArtifactFeedEvent) => void): () => void {
    return this.artifactsFeed.watchUpdates(machine, listener);
  }
  retryArtifacts(machine: ArtifactsMachineRef | null): void {
    this.artifactsFeed.retry(machine);
  }

  watchMemoryStatus(cb: (feed: MemoryStatusFeed) => void): () => void {
    return this.memoryFeed.watch(cb);
  }

  watchSettings(cb: (settings: HostSettings | null) => void): () => void {
    this.settingsWatchers.add(cb);
    if (this.settingsWatchers.size === 1 && this.snapshot.connection === "open") this.subscribeSettings();
    else cb(this.lastSettings);
    return () => {
      this.settingsWatchers.delete(cb);
      if (this.settingsWatchers.size > 0) return;
      if (this.settingsSubId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: this.settingsSubId });
      this.settingsSubId = null;
      this.lastSettings = null;
      this.lastExternalMcpInjectionEnabled = false;
      this.lastSettingsReadIssue = null;
    };
  }
  watchAppearance(cb: (appearance: ClientAppearanceSettings) => void): () => void {
    this.appearanceWatchers.add(cb);
    if (this.lastAppearance) cb(this.lastAppearance);
    return () => {
      this.appearanceWatchers.delete(cb);
    };
  }
  externalMcpInjectionEnabled(): boolean {
    return this.lastExternalMcpInjectionEnabled;
  }
  /** Non-null when the host could not read its settings file whole and refuses settings writes. */
  settingsReadIssue(): HostSettingsReadIssue | null {
    return this.lastSettingsReadIssue;
  }
  protected subscribeSettings() {
    this.settingsSubId = this.nextSubId("settings");
    this.send({ type: "subscribe_settings", subId: this.settingsSubId });
  }

  protected notifySettingsWatchers(settings: HostSettings | null) {
    notifyListeners(this.settingsWatchers, settings, (error) => this.platform.error("Host settings watcher failed", error));
  }

  updateSecretMetadata(id: string, patch: SecretMetadataPatch, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "update_secret_metadata", id, patch }, clientRequestId);
  }

  /** Only the window of the host's own computer gets an answer. */
  revealSecretField(id: string, field: VaultSecretField, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "reveal_secret_field", id, field }, clientRequestId);
  }

  vaultTotpCode(id: string, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "vault_totp_code", id }, clientRequestId);
  }

  holdComposerSecret(threadId: ThreadId, value: string, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "hold_composer_secret", threadId, value }, clientRequestId);
  }

  createVaultItem(item: NewVaultItem, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "create_vault_item", item }, clientRequestId);
  }

  /** The Vault keeps the earlier password. */
  changeVaultPassword(id: string, password: string, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "change_vault_password", id, password }, clientRequestId);
  }

  /**
   * Only the window of the host's own computer gets an answer. With another password saved and replace false nothing
   * changes and the outcome is exists.
   */
  saveVaultLogin(login: VaultPageLogin, replace: boolean, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "save_vault_login", login, replace }, clientRequestId);
  }

  /** Only the window of the host's own computer gets an answer. */
  checkVaultLogin(login: VaultPageLogin, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "check_vault_login", login }, clientRequestId);
  }

  listVaultAudit(query: { readonly id?: string; readonly cursor?: string } = {}, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "list_vault_audit", ...query }, clientRequestId);
  }

  lockVault(clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "lock_vault" }, clientRequestId);
  }

  /** Only the window of the host's own computer gets an answer. */
  unlockVault(passphrase?: string, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "unlock_vault", ...(passphrase === undefined ? {} : { passphrase }) }, clientRequestId);
  }

  scrubThreadSecret(threadId: ThreadId, value: string, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "scrub_thread_secret", threadId, value }, clientRequestId);
  }

  upsertMcpServer(name: string, server: McpServerInput, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "upsert_mcp_server", name, server, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  patchMcpServer(name: string, patch: { readonly enabled?: boolean; readonly removeKeys?: ReadonlyArray<string> }, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command(patchMcpServerBody(name, patch, machine), clientRequestId);
  }

  removeMcpServer(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_mcp_server", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  rescanGlobalSkills(optionsOrClientRequestId?: string | (RescanGlobalSkillsOptions & { readonly clientRequestId?: string })): Promise<CommandResult> {
    if (typeof optionsOrClientRequestId === "string" || optionsOrClientRequestId === undefined) {
      return this.command({ type: "rescan_global_skills" }, optionsOrClientRequestId ?? newId());
    }
    return this.command(rescanGlobalSkillsBody(optionsOrClientRequestId), optionsOrClientRequestId.clientRequestId ?? newId());
  }

  removeGlobalSkill(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_global_skill", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  projectServers(): boolean { return this.hostFlags.projectServers; }

  listProjectServers(projectId?: ProjectId): Promise<CommandResult> {
    return this.command({ type: "project_server_list", ...(projectId ? { projectId } : {}) });
  }

  readProjectServerLogs(serverId: string): Promise<CommandResult> {
    return this.command({ type: "project_server_logs", serverId });
  }

  projectServerAction(serverId: string, action: ProjectServerAction, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "project_server_action", serverId, action }, clientRequestId, { timeoutMs: PROJECT_SERVER_COMMAND_TIMEOUT_MS });
  }

  setProjectServerKeepRunning(serverId: string, keepRunning: boolean, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "project_server_set_keep_running", serverId, keepRunning }, clientRequestId);
  }

  stopAllProjectServers(projectId?: ProjectId, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "project_server_stop_all", ...(projectId ? { projectId } : {}) }, clientRequestId, { timeoutMs: PROJECT_SERVER_COMMAND_TIMEOUT_MS });
  }

  /** Tracked by reqId so an older host's anonymous `bad_frame` resolves it as unsupported. */
  private forwardReadCommand(body: ForwardReadBody, clientRequestId = newId()): Promise<CommandResult> {
    const kind = forwardReadKind(body.type as ForwardReadType);
    const track = kind === "client_settings"
      ? { add: (reqId: string) => this.clientSettingsReqIds.set(reqId, body.type as "client_settings_get" | "client_settings_update"), delete: (reqId: string) => this.clientSettingsReqIds.delete(reqId) }
      : kind === "appearance" ? this.appearanceReqIds : this.forwardReadReqIds;
    return awaitHostAnswer(this.answerPort, { frame: (reqId) => ({ ...body, reqId, clientRequestId }) as ClientFrame, timeoutMs: this.commandTimeoutMs, track });
  }

  clientSettingsCommand(body: { readonly type: "client_settings_get" } | { readonly type: "client_settings_update"; readonly patch: ClientSettingsPatch }): Promise<CommandResult> {
    return this.forwardReadCommand(body);
  }

  async readAppearance(clientRequestId = newId()): Promise<AppearanceReadAnswer> {
    const result = await this.forwardReadCommand({ type: "read_appearance" }, clientRequestId);
    if (!result.ok) return refusedAnswer(result.error);
    const value = parseAppearanceRead(result.value);
    return value ? { ok: true, value } : { ok: false, unsupported: true };
  }

  async updateAppearance(patch: AppearanceSettingsPatch, clientRequestId = newId()): Promise<AppearanceUpdateAnswer> {
    const result = await this.forwardReadCommand({ type: "update_appearance", ...patch }, clientRequestId);
    if (!result.ok) return refusedAnswer(result.error);
    const value = parseAppearanceUpdate(result.value);
    return { ok: true, ...(value ? { value } : {}) };
  }

  async listComposerSkills(
    input: { readonly threadId?: string | null; readonly cwd?: string | null; readonly machine?: MachineRef | null } = {},
    clientRequestId = newId(),
  ): Promise<ComposerSkillCatalogAnswer> {
    const target = input.threadId ? this.resolveThreadTarget(input.threadId, input.machine ?? undefined) : null;
    if (target?.machine) {
      if (this.hostFlags.remoteSkillsSupported !== true) return { ok: false, unsupported: true };
    } else if (input.machine) {
      // Threadless `rescan_global_skills` with `machine` routes through remote_settings (`remoteSkillsMcp`), not remote_panel (`remoteSkills`).
      if (this.hostFlags.remoteSkillsMcp !== true) return { ok: false, unsupported: true };
    }
    const remoteMachine = target?.machine ?? input.machine ?? null;
    const result = await this.forwardReadCommand(composerSkillsBody(input, target), clientRequestId);
    if (!result.ok) return refusedAnswer(result.error);
    const value = parseComposerSkillCatalog(result.value, remoteMachine ? undefined : input.cwd);
    return value ? { ok: true, value } : { ok: false, unsupported: true };
  }

  async listComputerUseTargets(input: { readonly threadId?: string | null } = {}, clientRequestId = newId()): Promise<ComputerUseTargetsAnswer> {
    const result = await this.forwardReadCommand({ type: "list_desktop_apps", ...(input.threadId ? { threadId: input.threadId } : {}) }, clientRequestId);
    if (!result.ok) return refusedAnswer(result.error);
    const value = parseComputerUseTargets(result.value);
    return value ? { ok: true, value } : { ok: false, unsupported: true };
  }

  private forwardFleetUpdateCommand(body: { readonly type: FleetCommandType }, clientRequestId: string): Promise<CommandResult> {
    return awaitHostAnswer(this.answerPort, {
      frame: (reqId) => ({ ...body, reqId, clientRequestId }) as unknown as ClientFrame,
      timeoutMs: commandTimeoutFor(this.commandTimeoutMs, HostClientState.DEFAULT_COMMAND_TIMEOUT_MS, FLEET_COMMAND_TIMEOUT_MS[body.type]),
      track: { add: (reqId) => this.fleetUpdateReqIds.set(reqId, body.type), delete: (reqId) => this.fleetUpdateReqIds.delete(reqId) },
    });
  }

  async fleetUpdateCheck(input: FleetUpdateCheckInput = {}, clientRequestId = newId()): Promise<FleetUpdateCheckAnswer> {
    const result = await this.forwardFleetUpdateCommand(fleetUpdateCheckBody(input), clientRequestId);
    return parsedAnswer(result, parseFleetUpdateCheckResult, "fleet_update_check");
  }

  async fleetUpdateApply(input: FleetUpdateApplyInput, clientRequestId = newId()): Promise<FleetUpdateApplyAnswer> {
    const result = await this.forwardFleetUpdateCommand(fleetUpdateApplyBody(input), clientRequestId);
    return parsedAnswer(result, parseFleetUpdateApplyResult, "fleet_update_apply");
  }

  async openCodexSync(input: OpenCodexSyncInput = {}, clientRequestId = newId()): Promise<OpenCodexSyncAnswer> {
    const result = await this.forwardFleetUpdateCommand(openCodexSyncBody(input), clientRequestId);
    return parsedAnswer(result, parseOpenCodexSyncResult, "opencodex_sync");
  }

  async sshHostPrepare(input: SshHostPrepareInput, clientRequestId = newId()): Promise<SshHostPrepareAnswer> {
    const result = await this.forwardFleetUpdateCommand(sshHostPrepareBody(input), clientRequestId);
    return parsedAnswer(result, parseSshHostPrepareResult, "ssh_host_prepare");
  }

  private async machineCommand<T>(body: CommandBody, key: string, fallback: string, options: { readonly timeoutMs?: number; readonly readOnly?: boolean; readonly retainWhileConnected?: boolean } = {}): Promise<ValueAnswer<T>> {
    return commandValueAnswer<T>(await this.command(body, newId(), options), key, fallback);
  }
  private static readonly NO_ANSWER = "The host did not answer.";

  sshHostsList(): Promise<{ readonly ok: true; readonly value: SshHostList } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "ssh_hosts_list" } as CommandBody, "sshHosts", "The host did not list SSH hosts.", { readOnly: true });
  }

  sshConnect(input: { readonly target: string; readonly user?: string; readonly port?: number; readonly trustToken?: string }): Promise<{ readonly ok: true; readonly value: SshConnectResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "ssh_connect", ...input } as CommandBody, "sshConnect", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.ssh_connect, retainWhileConnected: true });
  }

  sshForget(alias: string): Promise<{ readonly ok: true; readonly value: SshForgetResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "ssh_forget", alias } as CommandBody, "sshForget", HostClientSettings.NO_ANSWER);
  }

  tailnetPeersList(): Promise<{ readonly ok: true; readonly value: TailnetPeerList } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "tailnet_peers_list" } as CommandBody, "tailnetPeers", "The host did not list tailnet machines.", { readOnly: true });
  }

  lanLease(leaseId: string, release: boolean): Promise<{ readonly ok: true; readonly value: LanConnectionsStatus } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "lan_lease", leaseId, release } as CommandBody, "lanConnections", HostClientSettings.NO_ANSWER);
  }

  codeJoinStart(input: { readonly address: string; readonly name?: string }): Promise<{ readonly ok: true; readonly value: CodeJoinStarted } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "code_join_start", ...input } as CommandBody, "codeJoinStarted", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.code_join_start });
  }

  codeJoinFinish(joinId: string, confirm: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "code_join_finish", joinId, confirm } as CommandBody, "codeJoinResult", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.code_join_finish, retainWhileConnected: true });
  }

  codeJoinAnswer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinAnswer } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "code_join_answer", id, accept } as CommandBody, "codeJoinAnswer", HostClientSettings.NO_ANSWER);
  }

  accountJoinAnswer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly value: AccountJoinAnswer } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "account_join_answer", id, accept } as CommandBody, "accountJoinAnswer", HostClientSettings.NO_ANSWER);
  }

  machineInviteCreate(): Promise<{ readonly ok: true; readonly value: MachineInvite } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "machine_invite_create" } as CommandBody, "machineInvite", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.machine_invite_create });
  }

  machineJoinInvite(input: { readonly token: string; readonly name?: string }): Promise<{ readonly ok: true; readonly value: MachineJoinResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "machine_join_invite", ...input } as CommandBody, "machineJoin", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.machine_join_invite });
  }

  identityRead(): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string; readonly retryable: boolean }> {
    return this.machineCommand({ type: "identity_read" } as CommandBody, "identity", HostClientSettings.NO_ANSWER, { readOnly: true });
  }

  identitySet(input: { readonly ownerName?: string; readonly machineName?: string }): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "identity_set", ...input } as CommandBody, "identity", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.identity_set });
  }
}
