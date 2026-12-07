// GOAT 2 seam: host-backed hook for Settings › Skills & MCP (W4-3 Slice 1).
// Subscribes to HostClient connection + watchSettings and runs live update_settings,
// upsert_mcp_server, remove_mcp_server, rescan_global_skills, and remove_global_skill commands.
import { useEffect, useRef, useState } from "react";
import type {
  AgentToolListing,
  GlobalSkillsInventory,
  HostSettings,
  McpServerInput,
} from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import { DEFAULT_HOST_SETTINGS, type HostGeneralSettingsStatus } from "./generalSettingsHost.ts";
import {
  ensureGlobalSkillsLoaded,
  notifyGlobalSkillsSettingsChanged,
  removeGlobalSkillFromFeed,
  rescanGlobalSkillsFeed,
  syncGlobalSkillsSettingsFromHost,
  useGlobalSkillsFeed,
} from "./globalSkillsFeed.ts";
import { useRemoteGlobalSkills } from "./remoteGlobalSkills.ts";
import { useHostSettingsFeed } from "./hostSettingsFeed.ts";

export type SkillsMcpSettingsField =
  | "agentToolListing"
  | "enableAgentThemeWrites"
  | "disabledBuiltInSkills"
  | "disabledGlobalSkills";

export interface SkillsMcpSettingsPatch {
  readonly agentToolListing?: AgentToolListing;
  readonly enableAgentThemeWrites?: boolean;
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
  readonly targetLabel: string;
  /** True once the host advertises W4-3 Slice 2 external MCP & agentToolListing engine wiring. */
  readonly externalMcpInjectionEnabled: boolean;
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
    isRemoteScope,
    targetLabel,
    remoteMachine,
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
  const isRemoteScopeRef = useRef(isRemoteScope);
  isRemoteScopeRef.current = isRemoteScope;
  const scopeGenRef = useRef(scopeGeneration);
  scopeGenRef.current = scopeGeneration;
  const skillsFeed = useGlobalSkillsFeed(isRemoteScope ? null : client);
  // Another machine's own skills, read and changed there (Settings scoped to it).
  const remoteSkills = useRemoteGlobalSkills(client, isRemoteScope ? remoteMachine : null, status === "live");
  const remoteMachineRef = useRef(remoteMachine);
  remoteMachineRef.current = remoteMachine;
  const mountedClientRef = useRef<HostClient | null>(client);
  mountedClientRef.current = client;

  const rescanGlobalSkills = async (): Promise<HostActionOutcome<GlobalSkillsInventory>> => {
    if (!client) {
      const error = "Not connected to the GOAT host.";
      setDisconnectedSkillsError(error);
      return { ok: false, error };
    }
    if (isRemoteScopeRef.current) return remoteSkills.rescan();
    setDisconnectedSkillsError(null);
    return rescanGlobalSkillsFeed(client, { force: true });
  };

  // Automatically load the global skills inventory whenever the host settings feed becomes live,
  // reusing any in-flight reconnect rescan instead of issuing a duplicate RPC.
  // oxlint-disable-next-line goat/react-effect-budget -- load global skills inventory for local host when settings feed becomes live
  useEffect(() => {
    if (status === "live" && client && !isRemoteScope) {
      void ensureGlobalSkillsLoaded(client);
    }
  }, [status, client, isRemoteScope]);

  const removeGlobalSkill = async (
    name: string,
  ): Promise<HostActionOutcome<GlobalSkillsInventory>> => {
    if (!client) {
      const error = "Not connected to the GOAT host.";
      setDisconnectedSkillsError(error);
      return { ok: false, error };
    }
    if (isRemoteScopeRef.current) return remoteSkills.remove(name);
    setDisconnectedSkillsError(null);
    return removeGlobalSkillFromFeed(client, name);
  };

  const saveSettings = async (
    field: SkillsMcpSettingsField,
    patch: SkillsMcpSettingsPatch,
  ): Promise<HostActionOutcome> => {
    if (!client) {
      const error = "Not connected to the GOAT host.";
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
        : { ok: false, error: outcome.error || "Could not save this setting." };
    }
    setSaving((prev) => ({ ...prev, [field]: false }));
    if (!outcome.ok) {
      const error = outcome.error || "Could not save this setting on the host.";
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
      return { ok: false, error: "Not connected to the GOAT host." };
    }
    const target = isRemoteScopeRef.current ? remoteMachineRef.current : null;
    if (isRemoteScopeRef.current && !target) return { ok: false, error: `${targetLabel} is not available.` };
    const startGen = scopeGenRef.current;
    const result = await client.upsertMcpServer(name, server, undefined, target);
    if (!result.ok) {
      return {
        ok: false,
        error: result.error?.message || "Could not save MCP server on the host.",
      };
    }
    if (
      !mountedRef.current ||
      mountedClientRef.current !== client ||
      scopeGenRef.current !== startGen
    ) {
      return { ok: true, value: undefined };
    }
    if (result.value?.mcpServer) {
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
      return { ok: false, error: "Not connected to the GOAT host." };
    }
    const target = isRemoteScopeRef.current ? remoteMachineRef.current : null;
    if (isRemoteScopeRef.current && !target) return { ok: false, error: `${targetLabel} is not available.` };
    const startGen = scopeGenRef.current;
    const result = await client.removeMcpServer(name, undefined, target);
    if (!result.ok) {
      return {
        ok: false,
        error: result.error?.message || "Could not remove MCP server on the host.",
      };
    }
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
    targetLabel,
    externalMcpInjectionEnabled,
    saving,
    errors,
    skillsInventory: status !== "live" ? null : isRemoteScope ? remoteSkills.inventory : skillsFeed.inventory,
    skillsLoading: !client ? false : isRemoteScope ? remoteSkills.loading : skillsFeed.loading,
    skillsError: !client ? disconnectedSkillsError : isRemoteScope ? remoteSkills.error : skillsFeed.error,
    saveSettings,
    upsertMcpServer,
    removeMcpServer,
    rescanGlobalSkills,
    removeGlobalSkill,
  };
}
