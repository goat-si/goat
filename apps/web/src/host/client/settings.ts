// HostClient layer 7: host status, phones, artifacts, memory, settings and appearance, MCP and skills, forwarded reads, fleet updates, SSH, tailnet, code join and identity.
import type { HostStatus } from "../hostStatus.ts";
import type { ArtifactsFeed } from "../artifacts.ts";
import type { MachineRef as ArtifactsMachineRef } from "@goat2/contracts-rs";
import type { MachineIdentity, SshConnectResult, SshForgetResult, SshHostList, TailnetPeerList, CodeJoinStarted, CodeJoinResult, CodeJoinAnswer, LanConnectionsStatus } from "@goat2/contracts-rs";
import type { ClientFrame, CommandBody, CommandResult, HostSettings, McpServerInput, ThreadId } from "../wire.ts";
import type { ClientAppearanceSettings, EnvironmentThemeRecord, MachineColorRecord, MachineRef } from "@goat2/contracts-rs";
import type { PhonesFeed } from "../phones.ts";
import type { MemoryStatusFeed } from "../memory.ts";
import { isUnsupportedCommandError, parseComposerSkillCatalog, parseComputerUseTargets, type ComposerSkillCatalogAnswer, type ComputerUseTargetsAnswer } from "../composerCatalogRpc.ts";
import { parseFleetUpdateApplyResult, parseFleetUpdateCheckResult, parseOpenCodexSyncResult, parseSshHostPrepareResult, type FleetUpdateApplyAnswer, type FleetUpdateApplyInput, type FleetUpdateCheckAnswer, type FleetUpdateCheckInput, type OpenCodexSyncAnswer, type OpenCodexSyncInput, type SshHostPrepareAnswer, type SshHostPrepareInput } from "../fleetUpdateRpc.ts";
import { type AppearanceSettingsPatch, type AppearanceReadAnswer, type AppearanceUpdateAnswer, newId } from "./shared.ts";
import { HostClientState } from "./state.ts";
import { HostClientWatches } from "./watches.ts";

export abstract class HostClientSettings extends HostClientWatches {
  /** The host's live pressure, disk and run admission (host_status); the latest frame is replayed, null while unknown. */
  watchHostStatus(cb: (status: HostStatus | null) => void): () => void { return this.hostStatusFeed.watch(cb); }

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
  protected subscribeSettings() {
    this.settingsSubId = `settings-${++this.subCounter}`;
    this.send({ type: "subscribe_settings", subId: this.settingsSubId });
  }

  protected notifySettingsWatchers(settings: HostSettings | null) {
    for (const cb of this.settingsWatchers) {
      try { cb(settings); }
      catch (error) { console.error("Host settings watcher failed", error); }
    }
  }

  /** Create or update an external MCP server (W4-3). */
  upsertMcpServer(name: string, server: McpServerInput, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    // Another machine (host_status remoteMcpEdit): that machine stores the server and its secrets; nothing is kept here.
    return this.command({ type: "upsert_mcp_server", name, server, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  /** Turn an MCP server on or off and drop stored keys; the one MCP edit for another machine (no command, argument,
   * URL or secret text; host_status remoteSkillsMcp). */
  patchMcpServer(
    name: string,
    patch: { readonly enabled?: boolean; readonly removeKeys?: ReadonlyArray<string> },
    clientRequestId = newId(),
    machine?: MachineRef,
  ): Promise<CommandResult> {
    return this.command(
      {
        type: "patch_mcp_server",
        name,
        ...(patch.enabled !== undefined ? { enabled: patch.enabled } : {}),
        ...(patch.removeKeys && patch.removeKeys.length > 0 ? { removeKeys: [...patch.removeKeys] } : {}),
        ...(machine ? { machine } : {}),
      },
      clientRequestId,
    );
  }

  /** Remove an external MCP server and its stored secrets (W4-3). */
  removeMcpServer(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_mcp_server", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  /** Rescan skills across workspace (when `threadId`/`cwd` is given), `<dataDir>/skills`, and user-global roots. */
  rescanGlobalSkills(
    optionsOrClientRequestId?:
      | string
      | {
          readonly clientRequestId?: string;
          readonly threadId?: ThreadId;
          readonly cwd?: string;
          readonly includeBuiltIn?: boolean;
          /** Another machine's own global skills (Settings > Skills & MCP; host_status remoteSkillsMcp). */
          readonly machine?: MachineRef;
        },
  ): Promise<CommandResult> {
    if (typeof optionsOrClientRequestId === "string" || optionsOrClientRequestId === undefined) {
      return this.command({ type: "rescan_global_skills" }, optionsOrClientRequestId ?? newId());
    }
    const { clientRequestId = newId(), threadId, cwd, includeBuiltIn, machine } = optionsOrClientRequestId;
    return this.command(
      {
        type: "rescan_global_skills",
        ...(threadId !== undefined ? { threadId } : {}),
        ...(cwd !== undefined ? { cwd } : {}),
        ...(includeBuiltIn !== undefined ? { includeBuiltIn } : {}),
        ...(machine !== undefined ? { machine } : {}),
      },
      clientRequestId,
    );
  }

  /** Remove one global skill (`goat:<folder>`) and return the updated inventory (W4-3). */
  removeGlobalSkill(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_global_skill", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  private forwardReadCommand(
    body:
      | CommandBody<"rescan_global_skills" | "list_desktop_apps">
      | { readonly type: "read_appearance" }
      | ({ readonly type: "update_appearance" } & AppearanceSettingsPatch)
      | { readonly type: "client_settings_get" }
      | { readonly type: "client_settings_update"; readonly patch: import("../../onboarding/welcomeSettings.ts").WelcomeSettingsPatch },
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") {
      return Promise.resolve({
        type: "command_result",
        reqId,
        ok: false,
        error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true },
      });
    }
    return new Promise((resolve) => {
      const reqSet =
        body.type === "client_settings_get" || body.type === "client_settings_update"
          ? this.clientSettingsReqIds
          : body.type === "read_appearance" || body.type === "update_appearance"
          ? this.appearanceReqIds
          : this.forwardReadReqIds;
      const timer = setTimeout(() => {
        reqSet.delete(reqId);
        if (!this.pending.delete(reqId)) return;
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: {
            code: "unknown_outcome",
            reason: "no_answer",
            message: "No answer from the host yet.",
            retryable: false,
          },
        });
      }, this.commandTimeoutMs);
      if (reqSet instanceof Map) reqSet.set(reqId, body.type as "client_settings_get" | "client_settings_update");
      else reqSet.add(reqId);
      this.pending.set(reqId, (r) => {
        clearTimeout(timer);
        reqSet.delete(reqId);
        resolve(r);
      });
      this.send({ ...body, reqId, clientRequestId } as ClientFrame);
    });
  }

  clientSettingsCommand(body: { readonly type: "client_settings_get" } | { readonly type: "client_settings_update"; readonly patch: import("../../onboarding/welcomeSettings.ts").WelcomeSettingsPatch }): Promise<CommandResult> {
    return this.forwardReadCommand(body);
  }

  /** Reads host-persisted client appearance settings (`themeMode`, `themeId`, `customThemes`, `environmentTheme`, `machineColor`).
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to a host without WS appearance commands. */
  async readAppearance(clientRequestId = newId()): Promise<AppearanceReadAnswer> {
    const result = await this.forwardReadCommand({ type: "read_appearance" }, clientRequestId);
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const raw = (result.value as Record<string, unknown> | undefined)?.["appearance"] ?? result.value;
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
      return { ok: false, unsupported: true };
    }
    const obj = raw as Record<string, unknown>;
    const themeMode = typeof obj["themeMode"] === "string" ? obj["themeMode"] : "system";
    const themeId = typeof obj["themeId"] === "string" ? obj["themeId"] : typeof obj["activeThemeId"] === "string" ? obj["activeThemeId"] : undefined;
    const customThemes = Array.isArray(obj["customThemes"])
      ? (obj["customThemes"] as EnvironmentThemeRecord[])
      : [];
    const environmentTheme =
      obj["environmentTheme"] && typeof obj["environmentTheme"] === "object"
        ? (obj["environmentTheme"] as EnvironmentThemeRecord)
        : undefined;
    const machineColor =
      obj["machineColor"] && typeof obj["machineColor"] === "object"
        ? (obj["machineColor"] as MachineColorRecord)
        : undefined;
    return {
      ok: true,
      value: {
        themeMode,
        ...(themeId !== undefined ? { themeId } : {}),
        customThemes,
        ...(environmentTheme !== undefined ? { environmentTheme } : {}),
        ...(machineColor !== undefined ? { machineColor } : {}),
      },
    };
  }

  /** Persists client appearance settings (`themeMode`, `themeId`, `customThemes`) on the host when supported. */
  async updateAppearance(
    patch: AppearanceSettingsPatch,
    clientRequestId = newId(),
  ): Promise<AppearanceUpdateAnswer> {
    const result = await this.forwardReadCommand(
      { type: "update_appearance", ...patch },
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const raw = (result.value as Record<string, unknown> | undefined)?.["appearance"];
    return {
      ok: true,
      ...(raw && typeof raw === "object" && !Array.isArray(raw)
        ? { value: raw as ClientAppearanceSettings }
        : {}),
    };
  }

  /**
   * Read the unified composer skill catalog (`workspace`, `goat`, `antigravity`, `codex`, `claude`, `agents`, `builtIn`)
   * via `rescan_global_skills` scoped to the thread/workspace with built-ins included.
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to an older host.
   */
  async listComposerSkills(
    input: { readonly threadId?: string | null; readonly cwd?: string | null; readonly machine?: MachineRef | null } = {},
    clientRequestId = newId(),
  ): Promise<ComposerSkillCatalogAnswer> {
    // A thread on another machine: that machine's skills for the thread (its own workspace; no cwd from here), only
    // through a host that reads them there (REMOTE_THREAD_OPS rescan_global_skills since remoteSkills).
    const target = input.threadId ? this.resolveThreadTarget(input.threadId, input.machine ?? undefined) : null;
    if (target?.machine && this.remoteSkillsSupported !== true) return { ok: false, unsupported: true };
    const result = await this.forwardReadCommand(
      target?.machine
        ? { type: "rescan_global_skills", threadId: target.threadId, machine: target.machine, includeBuiltIn: true }
        : {
            type: "rescan_global_skills",
            ...(input.threadId ? { threadId: input.threadId } : {}),
            ...(input.cwd ? { cwd: input.cwd } : {}),
            includeBuiltIn: true,
          },
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseComposerSkillCatalog(result.value, target?.machine ? undefined : input.cwd);
    if (!parsed) {
      return { ok: false, unsupported: true };
    }
    return { ok: true, value: parsed };
  }

  /**
   * Read running/installed Computer Use apps and windows for unified `@` mentions via zero-prompt `list_desktop_apps`.
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to an older host.
   */
  async listComputerUseTargets(
    input: { readonly threadId?: string | null } = {},
    clientRequestId = newId(),
  ): Promise<ComputerUseTargetsAnswer> {
    const result = await this.forwardReadCommand(
      {
        type: "list_desktop_apps",
        ...(input.threadId ? { threadId: input.threadId } : {}),
      },
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseComputerUseTargets(result.value);
    if (!parsed) {
      return { ok: false, unsupported: true };
    }
    return { ok: true, value: parsed };
  }

  private forwardFleetUpdateCommand(
    body:
      | ({ readonly type: "fleet_update_check" } & FleetUpdateCheckInput)
      | ({ readonly type: "fleet_update_apply" } & FleetUpdateApplyInput)
      | ({ readonly type: "opencodex_sync" } & OpenCodexSyncInput)
      | ({ readonly type: "ssh_host_prepare" } & SshHostPrepareInput),
    timeoutMs: number,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") {
      return Promise.resolve({
        type: "command_result",
        reqId,
        ok: false,
        error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true },
      });
    }
    const effectiveTimeoutMs =
      this.commandTimeoutMs === HostClientState.DEFAULT_COMMAND_TIMEOUT_MS
        ? timeoutMs
        : this.commandTimeoutMs;
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        this.fleetUpdateReqIds.delete(reqId);
        if (!this.pending.delete(reqId)) return;
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: {
            code: "unknown_outcome",
            reason: "no_answer",
            message: "No answer from the host yet.",
            retryable: false,
          },
        });
      }, effectiveTimeoutMs);
      this.fleetUpdateReqIds.set(reqId, body.type);
      this.pending.set(reqId, (r) => {
        clearTimeout(timer);
        this.fleetUpdateReqIds.delete(reqId);
        resolve(r);
      });
      this.send({ ...body, reqId, clientRequestId } as unknown as ClientFrame);
    });
  }

  /** Check for app, server, and runtime updates across the fleet (`fleet_update_check`). */
  async fleetUpdateCheck(
    input: FleetUpdateCheckInput = {},
    clientRequestId = newId(),
  ): Promise<FleetUpdateCheckAnswer> {
    const result = await this.forwardFleetUpdateCommand(
      {
        type: "fleet_update_check",
        ...(input.force !== undefined ? { force: input.force } : {}),
        ...(input.hosts !== undefined ? { hosts: input.hosts } : {}),
      },
      30_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseFleetUpdateCheckResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected fleet_update_check response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }

  /** Apply selected app, server, and runtime updates across the fleet (`fleet_update_apply`). */
  async fleetUpdateApply(
    input: FleetUpdateApplyInput,
    clientRequestId = newId(),
  ): Promise<FleetUpdateApplyAnswer> {
    const body = {
      type: "fleet_update_apply",
      serverIds: [...input.serverIds],
      runtimeIds: [...input.runtimeIds],
    } satisfies Omit<Extract<ClientFrame, { type: "fleet_update_apply" }>, "reqId" | "clientRequestId">;
    const result = await this.forwardFleetUpdateCommand(
      body,
      120_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseFleetUpdateApplyResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected fleet_update_apply response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }

  /** Sync OpenCodex models and credentials from Home to child hosts (`opencodex_sync`). */
  async openCodexSync(
    input: OpenCodexSyncInput = {},
    clientRequestId = newId(),
  ): Promise<OpenCodexSyncAnswer> {
    const result = await this.forwardFleetUpdateCommand(
      {
        type: "opencodex_sync",
        ...(input.dryRun !== undefined ? { dryRun: input.dryRun } : {}),
        ...(input.hostIds !== undefined ? { hostIds: input.hostIds } : {}),
      },
      // The host may wait up to 5.5 minutes on one OpenCodex Child (P1-03.1): wait longer than it.
      480_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseOpenCodexSyncResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected opencodex_sync response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }

  /** The SSH hosts a person can pick in Add a machine (ssh_hosts_list; never replayed by the host). */
  async sshHostsList(): Promise<{ readonly ok: true; readonly value: SshHostList } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "ssh_hosts_list" } as CommandBody, newId(), { readOnly: true });
    const value = (result.value as { sshHosts?: SshHostList } | undefined)?.sshHosts;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not list SSH hosts." };
    return { ok: true, value };
  }

  /** Connect a machine over SSH (ssh_connect): checks, installs GOAT and joins it; can take minutes. */
  async sshConnect(input: {
    readonly target: string;
    readonly user?: string;
    readonly port?: number;
    readonly trustToken?: string;
  }): Promise<{ readonly ok: true; readonly value: SshConnectResult } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "ssh_connect", ...input } as CommandBody, newId(), { timeoutMs: 6 * 60_000, retainWhileConnected: true });
    const value = (result.value as { sshConnect?: SshConnectResult } | undefined)?.sshConnect;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Forget GOAT's alias and pinned key for an SSH host (ssh_forget). */
  async sshForget(alias: string): Promise<{ readonly ok: true; readonly value: SshForgetResult } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "ssh_forget", alias } as CommandBody);
    const value = (result.value as { sshForget?: SshForgetResult } | undefined)?.sshForget;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** This tailnet's online machines that are not in this fleet yet, GOAT ones first (tailnet_peers_list; never replayed
   * by the host, which reads Tailscale and asks each device again). */
  async tailnetPeersList(): Promise<{ readonly ok: true; readonly value: TailnetPeerList } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "tailnet_peers_list" } as CommandBody, newId(), { readOnly: true });
    const value = (result.value as { tailnetPeers?: TailnetPeerList } | undefined)?.tailnetPeers;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not list tailnet machines." };
    return { ok: true, value };
  }

  /** Take or renew (release false) or end (release true) an Add a machine lease (lan_lease, pen-lan-off rule 4 B):
   * connections on this network stay open while the dialog is open, so a new machine can join it with a code. */
  async lanLease(leaseId: string, release: boolean): Promise<{ readonly ok: true; readonly value: LanConnectionsStatus } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "lan_lease", leaseId, release } as CommandBody, newId());
    const value = (result.value as { lanConnections?: LanConnectionsStatus } | undefined)?.lanConnections;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Join the fleet of the GOAT machine at a tailnet address with a six-digit code (code_join_start): the code both
   * screens show. The join waits on the host until codeJoinFinish. */
  async codeJoinStart(input: { readonly address: string; readonly name?: string }): Promise<{ readonly ok: true; readonly value: CodeJoinStarted } | { readonly ok: false; readonly message: string }> {
    // The host reads the other machine's key, dials it and runs the handshake before it answers.
    const result = await this.command({ type: "code_join_start", ...input } as CommandBody, newId(), { timeoutMs: 60_000 });
    const value = (result.value as { codeJoinStarted?: CodeJoinStarted } | undefined)?.codeJoinStarted;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** End a started code join (code_join_finish): confirm when the codes match (then wait, up to 10 minutes, for the
   * other machine's person), or not when they differ. */
  async codeJoinFinish(joinId: string, confirm: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinResult } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "code_join_finish", joinId, confirm } as CommandBody, newId(), { timeoutMs: 12 * 60_000, retainWhileConnected: true });
    const value = (result.value as { codeJoinResult?: CodeJoinResult } | undefined)?.codeJoinResult;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Accept or decline a machine waiting in host_status.codeJoins (code_join_answer). */
  async codeJoinAnswer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinAnswer } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "code_join_answer", id, accept } as CommandBody);
    const value = (result.value as { codeJoinAnswer?: CodeJoinAnswer } | undefined)?.codeJoinAnswer;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** This machine's owner name, machine name and Tailscale-only state (identity_read; never replayed by the host). */
  async identityRead(): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string; readonly retryable: boolean }> {
    const result = await this.command({ type: "identity_read" } as CommandBody, newId(), { readOnly: true });
    const value = (result.value as { identity?: MachineIdentity } | undefined)?.identity;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer.", retryable: result.error?.retryable === true };
    return { ok: true, value };
  }

  /** Confirm or change the owner name and this machine's name (identity_set); an absent field keeps its value. */
  async identitySet(input: { readonly ownerName?: string; readonly machineName?: string }): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string }> {
    // Two Pen writes (up to 30 s each on the host) and a read: wait longer than the default command timeout.
    const result = await this.command({ type: "identity_set", ...input } as CommandBody, newId(), { timeoutMs: 90_000 });
    const value = (result.value as { identity?: MachineIdentity } | undefined)?.identity;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Install and verify the GOAT server on an SSH host (`ssh_host_prepare`). */
  async sshHostPrepare(
    input: SshHostPrepareInput,
    clientRequestId = newId(),
  ): Promise<SshHostPrepareAnswer> {
    const result = await this.forwardFleetUpdateCommand(
      {
        type: "ssh_host_prepare",
        host: input.host,
        ...(input.hostId !== undefined ? { hostId: input.hostId } : {}),
      },
      120_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseSshHostPrepareResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected ssh_host_prepare response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }
}
