// GOAT 2 seam: host-backed hook for Settings › Skills & MCP (W4-3 Slice 1).
// Subscribes to HostClient connection + watchSettings and runs live update_settings,
// upsert_mcp_server, remove_mcp_server, rescan_global_skills, and remove_global_skill commands.
// On one other machine of the fleet (R2 remote parity S2, host_status remoteSkillsMcp) the same commands run there
// over Pen 2; MCP secret values stay on that machine (only "keep" crosses).
import { useEffect, useRef, useState } from "react";
import type {
  AgentToolListing,
  GlobalSkillsInventory,
  HostSettings,
  HostSettingsReadIssue,
  MachineRef,
  McpServerInput,
} from "@goat2/contracts-rs";
import { requestSignInReconcile } from "./auth/signInReconcile.ts";
import type { HostClient } from "./host/client.ts";
import type { CommandResult } from "./host/wire.ts";
import { useHostCapability } from "./host/hostCapabilityHook.ts";
import { newId } from "./host/client.ts";
import { useLatestRef } from "./lib/useLatest.ts";
import { sendRemoteMutation } from "./host/remoteMutationKeys.ts";
import { applyMcpPatch, mcpPatchFor } from "./skillsMcpLogic.ts";
import { DEFAULT_HOST_SETTINGS, type HostGeneralSettingsStatus } from "./generalSettingsHost.ts";
import {
  ensureGlobalSkillsLoaded,
  notifyGlobalSkillsSettingsChanged,
  removeGlobalSkillFromFeed,
  rescanGlobalSkillsFeed,
  syncGlobalSkillsSettingsFromHost,
  useGlobalSkillsFeed,
} from "./globalSkillsFeed.ts";
import { useHostSettingsFeed } from "./hostSettingsFeed.ts";
import "./i18n/groups/providerSetup.ts";
import { webT } from "./i18n/index.ts";

export type SkillsMcpSettingsField =
  | "agentToolListing"
  | "enableAgentThemeWrites"
  | "mcpEagerServers"
  | "disabledBuiltInSkills"
  | "disabledGlobalSkills";

export interface SkillsMcpSettingsPatch {
  readonly agentToolListing?: AgentToolListing;
  readonly enableAgentThemeWrites?: boolean;
  readonly mcpEagerServers?: string[];
  readonly mcpLazyStartServers?: string[];
  readonly disabledBuiltInSkills?: ReadonlyArray<string>;
  readonly disabledGlobalSkills?: ReadonlyArray<string>;
}

export type HostActionOutcome<T = void> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: string };

export interface HostSkillsMcpState {
  readonly settings: HostSettings;
  readonly status: HostGeneralSettingsStatus;
  readonly unavailableReason: string | null;
  readonly isRemoteScope: boolean;
  /** One other machine whose skills and MCP servers this page manages over Pen 2 (null: this machine, or a home host
   * that does not forward them, or "All environments"). */
  readonly remoteTarget: MachineRef | null;
  /** The home host and that machine add and change whole MCP servers there (command, arguments, URL and secret
   * values sent once and stored only on that machine). False on this machine. */
  readonly remoteMcpEdit: boolean;
  readonly targetLabel: string;
  /** True once the host advertises W4-3 Slice 2 external MCP & agentToolListing engine wiring. */
  readonly externalMcpInjectionEnabled: boolean;
  /** What of the target host's settings file was not read (#5720): the servers listed are then not (all) the file's
   * own and the host refuses every change. Null when it read whole. */
  readonly settingsReadIssue: HostSettingsReadIssue | null;
  readonly saving: Readonly<Partial<Record<SkillsMcpSettingsField, boolean>>>;
  readonly errors: Readonly<Partial<Record<SkillsMcpSettingsField, string>>>;
  readonly skillsInventory: GlobalSkillsInventory | null;
  readonly skillsLoading: boolean;
  readonly skillsError: string | null;
  readonly saveSettings: (
    field: SkillsMcpSettingsField,
    patch: SkillsMcpSettingsPatch,
  ) => Promise<HostActionOutcome>;
  readonly upsertMcpServer: (name: string, server: McpServerInput) => Promise<HostActionOutcome>;
  readonly removeMcpServer: (name: string) => Promise<HostActionOutcome>;
  readonly rescanGlobalSkills: () => Promise<HostActionOutcome<GlobalSkillsInventory>>;
  readonly removeGlobalSkill: (name: string) => Promise<HostActionOutcome<GlobalSkillsInventory>>;
}

export function useHostSkillsMcpSettings(): HostSkillsMcpState {
  const [saving, setSaving] = useState<Partial<Record<SkillsMcpSettingsField, boolean>>>({});
  const [errors, setErrors] = useState<Partial<Record<SkillsMcpSettingsField, string>>>({});
  const [disconnectedSkillsError, setDisconnectedSkillsError] = useState<string | null>(null);

  const nextSaveIdRef = useRef(0);
  const saveSeqRef = useRef<Partial<Record<SkillsMcpSettingsField, number>>>({});
  const {
    client,
    liveSettings,
    setLiveSettings,
    status,
    unavailableReason,
    externalMcpInjectionEnabled,
    settingsReadIssue,
    isRemoteScope,
    isAllEnvironments,
    remoteMachine,
    targetLabel,
    scopeGeneration,
    savePatch,
  } = useHostSettingsFeed({
    onReset: () => {
      saveSeqRef.current = {};
      setSaving({});
      setErrors({});
      setDisconnectedSkillsError(null);
    },
    onLiveFrame: (next, activeClient) => {
      setErrors((prev) => (Object.keys(prev).length === 0 ? prev : {}));
      if (!isRemoteScopeRef.current) {
        syncGlobalSkillsSettingsFromHost(activeClient, next);
      }
    },
  });
  const isRemoteScopeRef = useLatestRef(isRemoteScope);
  // An older home host drops the unknown machine and would act on itself: only a host that forwards them gets these.
  const remoteSkillsMcp = useHostCapability(client, "remoteSkillsMcp") === true;
  // This host also adds and changes whole MCP servers there (command, arguments, URL, secret values).
  const remoteMcpEdit = useHostCapability(client, "remoteMcpEdit") === true;
  const remoteTarget: MachineRef | null =
    isRemoteScope && !isAllEnvironments && remoteSkillsMcp ? remoteMachine : null;
  const remoteTargetRef = useLatestRef(remoteTarget);
  const [remoteSkills, setRemoteSkills] = useState<RemoteSkillsState>(NO_REMOTE_SKILLS);
  const scopeGenRef = useLatestRef(scopeGeneration);
  const skillsFeed = useGlobalSkillsFeed(isRemoteScope ? null : client);
  const mountedClientRef = useLatestRef<HostClient | null>(client);

  const rescanGlobalSkills = async (): Promise<HostActionOutcome<GlobalSkillsInventory>> => {
    if (!client) {
      const error = webT("providerSetup.notConnected");
      setDisconnectedSkillsError(error);
      return { ok: false, error };
    }
    const target = remoteTargetRef.current;
    if (target) return loadRemoteSkills(client, target);
    if (isRemoteScopeRef.current) {
      return {
        ok: false,
        error: webT("providerSetup.skillsManagedOn", { machine: targetLabel }),
      };
    }
    setDisconnectedSkillsError(null);
    return rescanGlobalSkillsFeed(client, { force: true });
  };

  /** Another machine's own global skills (no thread, no folder from here), kept for the scope it was asked in. */
  const loadRemoteSkills = async (
    activeClient: HostClient,
    target: MachineRef,
    pending?: Promise<CommandResult>,
  ): Promise<HostActionOutcome<GlobalSkillsInventory>> => {
    const startGen = scopeGenRef.current;
    setRemoteSkills((prev) => ({ ...prev, generation: startGen, loading: true, error: null }));
    const result = await (pending ?? activeClient.rescanGlobalSkills({ machine: target }));
    const outcome = remoteSkillsOutcome(result, webT("providerSetup.skillsReadFailed"));
    if (scopeGenRef.current === startGen && mountedClientRef.current === activeClient) {
      setRemoteSkills((prev) => ({
        generation: startGen,
        loading: false,
        inventory: outcome.ok ? outcome.value : prev.generation === startGen ? prev.inventory : null,
        error: outcome.ok ? null : outcome.error,
      }));
    }
    return outcome;
  };

  // Automatically load the global skills inventory whenever the host settings feed becomes live,
  // reusing any in-flight reconnect rescan instead of issuing a duplicate RPC.
  // oxlint-disable-next-line goat/react-effect-budget -- load global skills inventory for local host when settings feed becomes live
  useEffect(() => {
    if (status === "live" && client && !isRemoteScope) {
      void ensureGlobalSkillsLoaded(client);
    }
    if (status === "live" && client && remoteTarget) {
      void loadRemoteSkills(client, remoteTarget);
    }
  }, [status, client, isRemoteScope, remoteTarget?.nodeId, scopeGeneration]);

  const removeGlobalSkill = async (
    name: string,
  ): Promise<HostActionOutcome<GlobalSkillsInventory>> => {
    if (!client) {
      const error = webT("providerSetup.notConnected");
      setDisconnectedSkillsError(error);
      return { ok: false, error };
    }
    const target = remoteTargetRef.current;
    if (target) {
      const pending = sendRemoteMutation(client, target, `remove_global_skill:${name}`, (key) =>
        client.removeGlobalSkill(name, key, target),
      );
      return loadRemoteSkills(client, target, pending);
    }
    if (isRemoteScopeRef.current) {
      return {
        ok: false,
        error: webT("providerSetup.skillsManagedOn", { machine: targetLabel }),
      };
    }
    setDisconnectedSkillsError(null);
    return removeGlobalSkillFromFeed(client, name);
  };

  const saveSettings = async (
    field: SkillsMcpSettingsField,
    patch: SkillsMcpSettingsPatch,
  ): Promise<HostActionOutcome> => {
    if (!client) {
      const error = webT("providerSetup.notConnected");
      setErrors((prev) => ({ ...prev, [field]: error }));
      return { ok: false, error };
    }
    const startGen = scopeGenRef.current;
    const seq = ++nextSaveIdRef.current;
    saveSeqRef.current[field] = seq;
    setSaving((prev) => ({ ...prev, [field]: true }));
    setErrors((prev) => {
      if (prev[field] === undefined) return prev;
      const next = { ...prev };
      delete next[field];
      return next;
    });
    const outcome = await savePatch({
      ...(patch.agentToolListing !== undefined
        ? { agentToolListing: patch.agentToolListing }
        : {}),
      ...(patch.mcpEagerServers !== undefined ? { mcpEagerServers: patch.mcpEagerServers } : {}),
      ...(patch.mcpLazyStartServers !== undefined ? { mcpLazyStartServers: patch.mcpLazyStartServers } : {}),
      ...(patch.enableAgentThemeWrites !== undefined
        ? { enableAgentThemeWrites: patch.enableAgentThemeWrites }
        : {}),
      ...(patch.disabledBuiltInSkills !== undefined
        ? { disabledBuiltInSkills: [...patch.disabledBuiltInSkills] }
        : {}),
      ...(patch.disabledGlobalSkills !== undefined
        ? { disabledGlobalSkills: [...patch.disabledGlobalSkills] }
        : {}),
    });
    if (
      mountedClientRef.current !== client ||
      scopeGenRef.current !== startGen ||
      saveSeqRef.current[field] !== seq
    ) {
      return outcome.ok
        ? { ok: true, value: undefined }
        : { ok: false, error: outcome.error || webT("settings.machines.standby.saveFailed") };
    }
    setSaving((prev) => ({ ...prev, [field]: false }));
    if (!outcome.ok) {
      const error = outcome.error || webT("providerSetup.saveOnHostFailed");
      setErrors((prev) => ({ ...prev, [field]: error }));
      return { ok: false, error };
    }
    setLiveSettings((prev) => {
      const base = prev ?? DEFAULT_HOST_SETTINGS;
      return {
        ...base,
        ...(patch.agentToolListing !== undefined
          ? { agentToolListing: patch.agentToolListing }
          : {}),
        ...(patch.mcpEagerServers !== undefined ? { mcpEagerServers: patch.mcpEagerServers } : {}),
        ...(patch.mcpLazyStartServers !== undefined ? { mcpLazyStartServers: patch.mcpLazyStartServers } : {}),
      ...(patch.enableAgentThemeWrites !== undefined
          ? { enableAgentThemeWrites: patch.enableAgentThemeWrites }
          : {}),
        ...(patch.disabledBuiltInSkills !== undefined
          ? { disabledBuiltInSkills: [...patch.disabledBuiltInSkills] }
          : {}),
        ...(patch.disabledGlobalSkills !== undefined
          ? { disabledGlobalSkills: [...patch.disabledGlobalSkills] }
          : {}),
      };
    });
    if (
      !isRemoteScopeRef.current &&
      (patch.disabledGlobalSkills !== undefined || patch.disabledBuiltInSkills !== undefined)
    ) {
      notifyGlobalSkillsSettingsChanged(client, {
        ...(patch.disabledGlobalSkills !== undefined
          ? { disabledGlobalSkills: patch.disabledGlobalSkills }
          : {}),
        ...(patch.disabledBuiltInSkills !== undefined
          ? { disabledBuiltInSkills: patch.disabledBuiltInSkills }
          : {}),
      });
    }
    return { ok: true, value: undefined };
  };

  const mountedRef = useRef(true);
  // oxlint-disable-next-line goat/react-effect-budget -- track mounted state for async MCP mutations
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const upsertMcpServer = async (
    name: string,
    server: McpServerInput,
  ): Promise<HostActionOutcome> => {
    if (!client) {
      return { ok: false, error: webT("providerSetup.notConnected") };
    }
    const target = remoteTargetRef.current;
    if (isRemoteScopeRef.current && !target) {
      return {
        ok: false,
        error: webT("providerSetup.mcpManagedOn", { machine: targetLabel }),
      };
    }
    const startGen = scopeGenRef.current;
    // Another machine: only on/off and dropped keys cross (patch_mcp_server); a new server or new command, argument,
    // URL or secret text is entered on that machine itself.
    const patch = target ? mcpPatchFor(liveSettings?.mcpServers[name], server) : null;
    if (target && !patch && remoteMcpEdit) {
      // The whole server goes to that machine once; its secrets are stored only there. The slot name never holds the
      // server's text (secret values stay out of it): each save is its own request, and a lost answer within it is
      // retried with the same key (a full replacement, so a replay changes nothing).
      const result = await sendRemoteMutation(client, target, `upsert_mcp_server:${name}:${newId()}`, (key) =>
        client.upsertMcpServer(name, server, key, target),
      );
      if (!result.ok) return { ok: false, error: result.error?.message || webT("providerSetup.mcpSaveThereFailed") };
      requestSignInReconcile("mcpOAuth");
      const savedConfig = result.value?.mcpServer;
      if (savedConfig && mountedRef.current && mountedClientRef.current === client && scopeGenRef.current === startGen) {
        setLiveSettings((prev) => {
          const base = prev ?? DEFAULT_HOST_SETTINGS;
          return { ...base, mcpServers: { ...base.mcpServers, [name]: savedConfig } };
        });
      }
      return { ok: true, value: undefined };
    }
    if (target && !patch) {
      return {
        ok: false,
        error: webT("providerSetup.mcpEditThere", { machine: targetLabel }),
      };
    }
    const result =
      target && patch
        ? await sendRemoteMutation(client, target, `patch_mcp_server:${name}:${JSON.stringify(patch)}`, (key) =>
            client.patchMcpServer(name, patch, key, target),
          )
        : await client.upsertMcpServer(name, server);
    if (!result.ok) {
      return {
        ok: false,
        error: result.error?.message || webT("providerSetup.mcpSaveFailed"),
      };
    }
    // Server edits can retire an OAuth connection (notably a URL retarget). The settings commit has
    // already answered here, and the status endpoint derives mismatched records as signed out, so one
    // reconcile is enough even while the backend's revocation sweep finishes asynchronously.
    requestSignInReconcile("mcpOAuth");
    if (
      !mountedRef.current ||
      mountedClientRef.current !== client ||
      scopeGenRef.current !== startGen
    ) {
      return { ok: true, value: undefined };
    }
    if (patch) {
      setLiveSettings((prev) => {
        const shown = prev?.mcpServers[name];
        return prev && shown ? { ...prev, mcpServers: { ...prev.mcpServers, [name]: applyMcpPatch(shown, patch) } } : prev;
      });
    } else if (result.value?.mcpServer) {
      const savedConfig = result.value.mcpServer;
      setLiveSettings((prev) => {
        const base = prev ?? DEFAULT_HOST_SETTINGS;
        return {
          ...base,
          mcpServers: { ...base.mcpServers, [name]: savedConfig },
        };
      });
    }
    return { ok: true, value: undefined };
  };

  const removeMcpServer = async (name: string): Promise<HostActionOutcome> => {
    if (!client) {
      return { ok: false, error: webT("providerSetup.notConnected") };
    }
    const target = remoteTargetRef.current;
    if (isRemoteScopeRef.current && !target) {
      return {
        ok: false,
        error: webT("providerSetup.mcpManagedOn", { machine: targetLabel }),
      };
    }
    const startGen = scopeGenRef.current;
    const result = target
      ? await sendRemoteMutation(client, target, `remove_mcp_server:${name}`, (key) =>
          client.removeMcpServer(name, key, target),
        )
      : await client.removeMcpServer(name);
    if (!result.ok) {
      return {
        ok: false,
        error: result.error?.message || webT("providerSetup.mcpRemoveFailed"),
      };
    }
    requestSignInReconcile("mcpOAuth");
    if (
      !mountedRef.current ||
      mountedClientRef.current !== client ||
      scopeGenRef.current !== startGen
    ) {
      return { ok: true, value: undefined };
    }
    setLiveSettings((prev) => {
      if (!prev) return prev;
      const nextServers = { ...prev.mcpServers };
      delete nextServers[name];
      return { ...prev, mcpServers: nextServers };
    });
    return { ok: true, value: undefined };
  };

  return {
    settings: liveSettings ?? DEFAULT_HOST_SETTINGS,
    status,
    unavailableReason,
    isRemoteScope,
    remoteTarget,
    remoteMcpEdit: remoteTarget !== null && remoteMcpEdit,
    targetLabel,
    externalMcpInjectionEnabled,
    // "All environments" shows one machine's settings as a representative and saves to every machine: one machine's
    // read issue is not the page's.
    settingsReadIssue: status === "live" && !isAllEnvironments ? settingsReadIssue : null,
    saving,
    errors,
    ...(remoteTarget
      ? {
          skillsInventory:
            status === "live" && remoteSkills.generation === scopeGeneration ? remoteSkills.inventory : null,
          skillsLoading: remoteSkills.generation === scopeGeneration && remoteSkills.loading,
          skillsError:
            remoteSkills.generation === scopeGeneration ? remoteSkills.error : disconnectedSkillsError,
        }
      : {
          skillsInventory: !isRemoteScope && status === "live" ? skillsFeed.inventory : null,
          skillsLoading: !isRemoteScope && client ? skillsFeed.loading : false,
          skillsError: !isRemoteScope && client ? skillsFeed.error : disconnectedSkillsError,
        }),
    saveSettings,
    upsertMcpServer,
    removeMcpServer,
    rescanGlobalSkills,
    removeGlobalSkill,
  };
}

interface RemoteSkillsState {
  /** The scope generation the state belongs to (a machine switch shows nothing stale). */
  readonly generation: number;
  readonly inventory: GlobalSkillsInventory | null;
  readonly loading: boolean;
  readonly error: string | null;
}

const NO_REMOTE_SKILLS: RemoteSkillsState = { generation: 0, inventory: null, loading: false, error: null };

function remoteSkillsOutcome(
  result: CommandResult,
  fallback: string,
): HostActionOutcome<GlobalSkillsInventory> {
  if (!result.ok) return { ok: false, error: result.error?.message || fallback };
  const inventory = result.value?.globalSkills;
  return inventory ? { ok: true, value: inventory } : { ok: false, error: fallback };
}
