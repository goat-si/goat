// HostClient layer 7: host status, phones, artifacts, memory, settings and appearance, MCP and skills, forwarded reads, fleet updates, SSH, tailnet, code join and identity.
// Command bodies, the pending-answer lifecycle and answer shaping live in @goat2/client (settingsCommands.ts); this layer plugs this client in.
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
import type { ClientAppearanceSettings, MachineRef, ProjectId, ProjectServerAction } from "@goat2/contracts-rs";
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

/** A client_settings_update patch: the welcome fields the host keeps (Web: onboarding/welcomeSettings.ts
 * WelcomeSettingsPatch, whose default selection is providers/defaultSelection.ts Selection). */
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
  /**
   * The host's live pressure, disk and run admission (host_status); the latest frame is replayed, null while unknown. The
   * event says why: "status", "error" (the host refused subscribe_host_status) or "reset" (connection opened or closed).
   */
  watchHostStatus(cb: (status: HostStatus | null, event: HostStatusEvent) => void): () => void { return this.hostStatusFeed.watch(cb); }

  remoteBotOwner(nodeId: string, botId: string) { return this.hostStatusFeed.remoteBotOwner(nodeId, botId); }

  /** host_status.lanConnections (docs/design/pen-lan-off.md): connections on this network, null on a host without the
   * switch (an older host, or before host_status arrives). */
  watchLanConnections(cb: (lan: LanConnectionsStatus | null) => void): () => void {
    return this.hostStatusFeed.watch((status) => cb((status as { lanConnections?: LanConnectionsStatus } | null)?.lanConnections ?? null));
  }

  /** Paired phones and waiting pairings (phones.ts); the latest feed is replayed to a new watcher. */
  watchPhones(cb: (feed: PhonesFeed) => void): () => void {
    return this.phonesFeed.watch(cb);
  }

  /** Durable artifacts (artifacts.ts): whether the host has them and every machine scope some view uses. */
  watchArtifacts(cb: (feed: ArtifactsFeed) => void): () => void {
    return this.artifactsFeed.watch(cb);
  }
  /** Keeps one machine's artifacts (null: this machine) listed and live until the returned release runs. */
  holdArtifacts(machine: ArtifactsMachineRef | null): () => void {
    return this.artifactsFeed.use(machine);
  }
  /** Keeps one artifact read and live, without listing its machine, until the returned release runs. */
  holdArtifactRecord(machine: ArtifactsMachineRef | null, artifactId: string, changed: () => void): () => void {
    return this.artifactsFeed.useRecord(machine, artifactId, changed);
  }
  /** The held artifact's view; the same object until it changes. */
  artifactRecord(machine: ArtifactsMachineRef | null, artifactId: string): ArtifactRecordView {
    return this.artifactsFeed.record(machine, artifactId);
  }
  /** Keeps a window on one machine's artifacts read and live until the returned release runs. It reads one page. */
  holdArtifactWindow(machine: ArtifactsMachineRef | null, source: ArtifactPageSource, changed: () => void): () => void {
    return this.artifactsFeed.useWindow(machine, source, changed);
  }
  /** The held window's view; the same object until it changes. */
  artifactWindow(machine: ArtifactsMachineRef | null, source: ArtifactPageSource): ArtifactWindowView {
    return this.artifactsFeed.window(machine, source);
  }
  /** Reads the held window's next page, or again the one that failed. */
  loadMoreArtifacts(machine: ArtifactsMachineRef | null, source: ArtifactPageSource): void {
    this.artifactsFeed.loadMore(machine, source);
  }
  /** Keeps one filter's library counts read and live until the returned release runs. */
  holdArtifactFacets(machine: ArtifactsMachineRef | null, filter: ArtifactLibraryFilter, changed: () => void): () => void {
    return this.artifactsFeed.useFacets(machine, filter, changed);
  }
  /** The held counts' view; the same object until they change. */
  artifactFacets(machine: ArtifactsMachineRef | null, filter: ArtifactLibraryFilter): ArtifactFacetsView {
    return this.artifactsFeed.facets(machine, filter);
  }
  /** Tells every change of one machine's artifacts until the returned release runs, without listing or reading any. */
  watchArtifactUpdates(machine: ArtifactsMachineRef | null, listener: (event: ArtifactFeedEvent) => void): () => void {
    return this.artifactsFeed.watchUpdates(machine, listener);
  }
  retryArtifacts(machine: ArtifactsMachineRef | null): void {
    this.artifactsFeed.retry(machine);
  }

  /** Live memory and multi-device sync status (subscribe_memory -> memory_status). */
  watchMemoryStatus(cb: (feed: MemoryStatusFeed) => void): () => void {
    return this.memoryFeed.watch(cb);
  }

  /** The host's settings (settings frame): the latest now, if any, then every change; null while unknown or when the host
   * refuses the feed (the caller keeps its own value then). The last value stays while disconnected; resubscribes on
   * reconnect. */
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
  /** Subscribes to live host `appearance_updated` frames (emitted when AppearanceStore mutates). */
  watchAppearance(cb: (appearance: ClientAppearanceSettings) => void): () => void {
    this.appearanceWatchers.add(cb);
    if (this.lastAppearance) cb(this.lastAppearance);
    return () => {
      this.appearanceWatchers.delete(cb);
    };
  }
  /** True when the host advertises W4-3 Slice 2 external MCP / agentToolListing engine injection. */
  externalMcpInjectionEnabled(): boolean {
    return this.lastExternalMcpInjectionEnabled;
  }
  /** What of the connected host's settings file was not read (#5720): the settings are then not (all) the file's own
   * and the host refuses every settings change. Null when it read whole, or from a host that does not say. */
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

  /** Create or update an external MCP server (W4-3). Another machine (host_status remoteMcpEdit): that machine stores the
   * server and its secrets; nothing is kept here. */
  upsertMcpServer(name: string, server: McpServerInput, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "upsert_mcp_server", name, server, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  /** Turn an MCP server on or off and drop stored keys; the one MCP edit for another machine (no command, argument,
   * URL or secret text; host_status remoteSkillsMcp). */
  patchMcpServer(name: string, patch: { readonly enabled?: boolean; readonly removeKeys?: ReadonlyArray<string> }, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command(patchMcpServerBody(name, patch, machine), clientRequestId);
  }

  /** Remove an external MCP server and its stored secrets (W4-3). */
  removeMcpServer(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_mcp_server", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  /** Rescan skills across workspace (when `threadId`/`cwd` is given), `<dataDir>/skills`, and user-global roots. */
  rescanGlobalSkills(optionsOrClientRequestId?: string | (RescanGlobalSkillsOptions & { readonly clientRequestId?: string })): Promise<CommandResult> {
    if (typeof optionsOrClientRequestId === "string" || optionsOrClientRequestId === undefined) {
      return this.command({ type: "rescan_global_skills" }, optionsOrClientRequestId ?? newId());
    }
    return this.command(rescanGlobalSkillsBody(optionsOrClientRequestId), optionsOrClientRequestId.clientRequestId ?? newId());
  }

  /** Remove one global skill (`goat:<folder>`) and return the updated inventory (W4-3). */
  removeGlobalSkill(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_global_skill", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  // The local servers of projects on this machine. Sent only while host_status.projectServers. Answers: value.projectServers.

  /** host_status.projectServers; false before a status and from an older host. */
  projectServers(): boolean { return this.hostFlags.projectServers; }

  /** The servers of one project, or of all. */
  listProjectServers(projectId?: ProjectId): Promise<CommandResult> {
    return this.command({ type: "project_server_list", ...(projectId ? { projectId } : {}) });
  }

  /** The redacted end of a server's output (value.projectServers.logs). */
  readProjectServerLogs(serverId: string): Promise<CommandResult> {
    return this.command({ type: "project_server_logs", serverId });
  }

  projectServerAction(serverId: string, action: ProjectServerAction, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "project_server_action", serverId, action }, clientRequestId, { timeoutMs: PROJECT_SERVER_COMMAND_TIMEOUT_MS });
  }

  /** The person keeps a server past the idle limit, or lets it go. */
  setProjectServerKeepRunning(serverId: string, keepRunning: boolean, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "project_server_set_keep_running", serverId, keepRunning }, clientRequestId);
  }

  /** Stops all of them, also those that are kept running. */
  stopAllProjectServers(projectId?: ProjectId, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "project_server_stop_all", ...(projectId ? { projectId } : {}) }, clientRequestId, { timeoutMs: PROJECT_SERVER_COMMAND_TIMEOUT_MS });
  }

  /** A read the host answers by reqId, tracked so an older host's anonymous refusal resolves it as unsupported. */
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

  /** Reads host-persisted client appearance settings (`themeMode`, `themeId`, `customThemes`, `environmentTheme`, `machineColor`).
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to a host without WS appearance commands. */
  async readAppearance(clientRequestId = newId()): Promise<AppearanceReadAnswer> {
    const result = await this.forwardReadCommand({ type: "read_appearance" }, clientRequestId);
    if (!result.ok) return refusedAnswer(result.error);
    const value = parseAppearanceRead(result.value);
    return value ? { ok: true, value } : { ok: false, unsupported: true };
  }

  /** Persists client appearance settings (`themeMode`, `themeId`, `customThemes`) on the host when supported. */
  async updateAppearance(patch: AppearanceSettingsPatch, clientRequestId = newId()): Promise<AppearanceUpdateAnswer> {
    const result = await this.forwardReadCommand({ type: "update_appearance", ...patch }, clientRequestId);
    if (!result.ok) return refusedAnswer(result.error);
    const value = parseAppearanceUpdate(result.value);
    return { ok: true, ...(value ? { value } : {}) };
  }

  /**
   * Read the unified composer skill catalog (`workspace`, `goat`, `antigravity`, `codex`, `claude`, `agents`, `builtIn`)
   * via `rescan_global_skills` scoped to the thread/workspace with built-ins included. A thread on another machine reads
   * that machine's skills (its own workspace; no cwd from here), only through a host that reads them there
   * (REMOTE_THREAD_OPS rescan_global_skills since remoteSkills). Reports `{ ok: false, unsupported: true }` on an older host.
   */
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

  /**
   * Read running/installed Computer Use apps and windows for unified `@` mentions via zero-prompt `list_desktop_apps`.
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to an older host.
   */
  async listComputerUseTargets(input: { readonly threadId?: string | null } = {}, clientRequestId = newId()): Promise<ComputerUseTargetsAnswer> {
    const result = await this.forwardReadCommand({ type: "list_desktop_apps", ...(input.threadId ? { threadId: input.threadId } : {}) }, clientRequestId);
    if (!result.ok) return refusedAnswer(result.error);
    const value = parseComputerUseTargets(result.value);
    return value ? { ok: true, value } : { ok: false, unsupported: true };
  }

  /** A long fleet command, tracked so an older host's anonymous refusal resolves it as unsupported. */
  private forwardFleetUpdateCommand(body: { readonly type: FleetCommandType }, clientRequestId: string): Promise<CommandResult> {
    return awaitHostAnswer(this.answerPort, {
      frame: (reqId) => ({ ...body, reqId, clientRequestId }) as unknown as ClientFrame,
      timeoutMs: commandTimeoutFor(this.commandTimeoutMs, HostClientState.DEFAULT_COMMAND_TIMEOUT_MS, FLEET_COMMAND_TIMEOUT_MS[body.type]),
      track: { add: (reqId) => this.fleetUpdateReqIds.set(reqId, body.type), delete: (reqId) => this.fleetUpdateReqIds.delete(reqId) },
    });
  }

  /** Check for app, server, and runtime updates across the fleet (`fleet_update_check`). */
  async fleetUpdateCheck(input: FleetUpdateCheckInput = {}, clientRequestId = newId()): Promise<FleetUpdateCheckAnswer> {
    const result = await this.forwardFleetUpdateCommand(fleetUpdateCheckBody(input), clientRequestId);
    return parsedAnswer(result, parseFleetUpdateCheckResult, "fleet_update_check");
  }

  /** Apply selected app, server, and runtime updates across the fleet (`fleet_update_apply`). */
  async fleetUpdateApply(input: FleetUpdateApplyInput, clientRequestId = newId()): Promise<FleetUpdateApplyAnswer> {
    const result = await this.forwardFleetUpdateCommand(fleetUpdateApplyBody(input), clientRequestId);
    return parsedAnswer(result, parseFleetUpdateApplyResult, "fleet_update_apply");
  }

  /** Sync OpenCodex models and credentials from Home to child hosts (`opencodex_sync`). */
  async openCodexSync(input: OpenCodexSyncInput = {}, clientRequestId = newId()): Promise<OpenCodexSyncAnswer> {
    const result = await this.forwardFleetUpdateCommand(openCodexSyncBody(input), clientRequestId);
    return parsedAnswer(result, parseOpenCodexSyncResult, "opencodex_sync");
  }

  /** Install and verify the GOAT server on an SSH host (`ssh_host_prepare`). */
  async sshHostPrepare(input: SshHostPrepareInput, clientRequestId = newId()): Promise<SshHostPrepareAnswer> {
    const result = await this.forwardFleetUpdateCommand(sshHostPrepareBody(input), clientRequestId);
    return parsedAnswer(result, parseSshHostPrepareResult, "ssh_host_prepare");
  }

  /** A machine command's keyed value (sshHosts, identity, ...) or the host's message. */
  private async machineCommand<T>(body: CommandBody, key: string, fallback: string, options: { readonly timeoutMs?: number; readonly readOnly?: boolean; readonly retainWhileConnected?: boolean } = {}): Promise<ValueAnswer<T>> {
    return commandValueAnswer<T>(await this.command(body, newId(), options), key, fallback);
  }
  private static readonly NO_ANSWER = "The host did not answer.";

  /** The SSH hosts a person can pick in Add a machine (ssh_hosts_list; never replayed by the host). */
  sshHostsList(): Promise<{ readonly ok: true; readonly value: SshHostList } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "ssh_hosts_list" } as CommandBody, "sshHosts", "The host did not list SSH hosts.", { readOnly: true });
  }

  /** Connect a machine over SSH (ssh_connect): checks, installs GOAT and joins it; can take minutes. */
  sshConnect(input: { readonly target: string; readonly user?: string; readonly port?: number; readonly trustToken?: string }): Promise<{ readonly ok: true; readonly value: SshConnectResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "ssh_connect", ...input } as CommandBody, "sshConnect", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.ssh_connect, retainWhileConnected: true });
  }

  /** Forget GOAT's alias and pinned key for an SSH host (ssh_forget). */
  sshForget(alias: string): Promise<{ readonly ok: true; readonly value: SshForgetResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "ssh_forget", alias } as CommandBody, "sshForget", HostClientSettings.NO_ANSWER);
  }

  /** This tailnet's online machines that are not in this fleet yet, GOAT ones first (tailnet_peers_list; never replayed
   * by the host, which reads Tailscale and asks each device again). */
  tailnetPeersList(): Promise<{ readonly ok: true; readonly value: TailnetPeerList } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "tailnet_peers_list" } as CommandBody, "tailnetPeers", "The host did not list tailnet machines.", { readOnly: true });
  }

  /** Take or renew (release false) or end (release true) an Add a machine lease (lan_lease, pen-lan-off rule 4 B):
   * connections on this network stay open while the dialog is open, so a new machine can join it with a code. */
  lanLease(leaseId: string, release: boolean): Promise<{ readonly ok: true; readonly value: LanConnectionsStatus } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "lan_lease", leaseId, release } as CommandBody, "lanConnections", HostClientSettings.NO_ANSWER);
  }

  /** Join the fleet of the GOAT machine at a tailnet address with a six-digit code (code_join_start): the code both
   * screens show. The join waits on the host until codeJoinFinish. */
  codeJoinStart(input: { readonly address: string; readonly name?: string }): Promise<{ readonly ok: true; readonly value: CodeJoinStarted } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "code_join_start", ...input } as CommandBody, "codeJoinStarted", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.code_join_start });
  }

  /** End a started code join (code_join_finish): confirm when the codes match (then wait, up to 10 minutes, for the
   * other machine's person), or not when they differ. */
  codeJoinFinish(joinId: string, confirm: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "code_join_finish", joinId, confirm } as CommandBody, "codeJoinResult", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.code_join_finish, retainWhileConnected: true });
  }

  /** Accept or decline a machine waiting in host_status.codeJoins (code_join_answer). */
  codeJoinAnswer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinAnswer } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "code_join_answer", id, accept } as CommandBody, "codeJoinAnswer", HostClientSettings.NO_ANSWER);
  }

  /** Approve or deny a machine waiting in host_status.accountJoinApprovals (account_join_answer). */
  accountJoinAnswer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly value: AccountJoinAnswer } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "account_join_answer", id, accept } as CommandBody, "accountJoinAnswer", HostClientSettings.NO_ANSWER);
  }

  /** Mint a single-use Pen 2 desktop-to-desktop invite token and OS install commands (machine_invite_create). */
  machineInviteCreate(): Promise<{ readonly ok: true; readonly value: MachineInvite } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "machine_invite_create" } as CommandBody, "machineInvite", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.machine_invite_create });
  }

  /** Join another machine's Pen 2 fleet with a single-use invite token (machine_join_invite). */
  machineJoinInvite(input: { readonly token: string; readonly name?: string }): Promise<{ readonly ok: true; readonly value: MachineJoinResult } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "machine_join_invite", ...input } as CommandBody, "machineJoin", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.machine_join_invite });
  }

  /** This machine's owner name, machine name and Tailscale-only state (identity_read; never replayed by the host). */
  identityRead(): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string; readonly retryable: boolean }> {
    return this.machineCommand({ type: "identity_read" } as CommandBody, "identity", HostClientSettings.NO_ANSWER, { readOnly: true });
  }

  /** Confirm or change the owner name and this machine's name (identity_set); an absent field keeps its value. */
  identitySet(input: { readonly ownerName?: string; readonly machineName?: string }): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string }> {
    return this.machineCommand({ type: "identity_set", ...input } as CommandBody, "identity", HostClientSettings.NO_ANSWER, { timeoutMs: MACHINE_COMMAND_TIMEOUT_MS.identity_set });
  }
}
