// GOAT 2 seam: host-backed hook for Settings › Skills & MCP (W4-3 Slice 1).
// Subscribes to HostClient connection + watchSettings and runs live update_settings,
// upsert_mcp_server, remove_mcp_server, rescan_global_skills, and remove_global_skill commands.
import { useCallback, useEffect, useRef, useState } from "react";
import type {
  AgentToolListing,
  GlobalSkillsInventory,
  HostSettings,
  McpServerInput,
} from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { DEFAULT_HOST_SETTINGS, type HostGeneralSettingsStatus } from "./generalSettingsHost.ts";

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

function initialStatusForClient(client: HostClient | null): HostGeneralSettingsStatus {
  if (!client) return "unavailable";
  const snap = client.getSnapshot();
  if (snap.connection === "closed") return "unavailable";
  if (snap.connection === "connecting" && snap.everConnected) return "unavailable";
  return "loading";
}

export function useHostSkillsMcpSettings(): HostSkillsMcpState {
  const client = useOptionalHostClient();
  const [liveSettings, setLiveSettings] = useState<HostSettings | null>(null);
  const [externalMcpInjectionEnabled, setExternalMcpInjectionEnabled] = useState(false);
  const [status, setStatus] = useState<HostGeneralSettingsStatus>(() =>
    initialStatusForClient(client),
  );
  const [saving, setSaving] = useState<Partial<Record<SkillsMcpSettingsField, boolean>>>({});
  const [errors, setErrors] = useState<Partial<Record<SkillsMcpSettingsField, string>>>({});
  const [skillsInventory, setSkillsInventory] = useState<GlobalSkillsInventory | null>(null);
  const [skillsLoading, setSkillsLoading] = useState(false);
  const [skillsError, setSkillsError] = useState<string | null>(null);

  const saveSeqRef = useRef<Partial<Record<SkillsMcpSettingsField, number>>>({});
  const skillsSeqRef = useRef(0);
  const mountedClientRef = useRef<HostClient | null>(client);
  mountedClientRef.current = client;

  useEffect(() => {
    saveSeqRef.current = {};
    skillsSeqRef.current += 1;
    setSaving({});
    setErrors({});
    setSkillsInventory(null);
    setSkillsError(null);
    setSkillsLoading(false);

    if (!client) {
      setLiveSettings(null);
      setExternalMcpInjectionEnabled(false);
      setStatus("unavailable");
      return;
    }

    let active = true;
    let refused = false;
    let latest: HostSettings | null = null;
    let inWatchInit = true;

    const syncStatus = () => {
      if (!active) return;
      const snap = client.getSnapshot();
      if (snap.connection !== "open") {
        refused = false;
        latest = null;
        if (snap.connection === "closed") {
          setStatus("unavailable");
        } else {
          setStatus(snap.everConnected ? "unavailable" : "loading");
        }
        return;
      }
      if (refused) {
        setStatus("unavailable");
        return;
      }
      setStatus(latest !== null ? "live" : "loading");
    };

    const stopWatch = client.watchSettings((next) => {
      if (!active) return;
      if (next !== null) {
        if (inWatchInit && client.getSnapshot().connection !== "open") {
          latest = null;
        } else {
          refused = false;
          latest = next;
          setLiveSettings(next);
          setExternalMcpInjectionEnabled(client.externalMcpInjectionEnabled());
          setErrors((prev) => (Object.keys(prev).length === 0 ? prev : {}));
        }
      } else if (!inWatchInit) {
        refused = true;
        latest = null;
        setLiveSettings(null);
        setExternalMcpInjectionEnabled(false);
      }
      syncStatus();
    });
    inWatchInit = false;

    const stopConn = client.subscribe(syncStatus);
    syncStatus();

    return () => {
      active = false;
      stopConn();
      stopWatch();
    };
  }, [client]);

  const rescanGlobalSkills = useCallback(async (): Promise<
    HostActionOutcome<GlobalSkillsInventory>
  > => {
    if (!client) {
      const error = "Not connected to the GOAT host.";
      setSkillsError(error);
      return { ok: false, error };
    }
    const seq = ++skillsSeqRef.current;
    setSkillsLoading(true);
    setSkillsError(null);
    const result = await client.rescanGlobalSkills();
    if (mountedClientRef.current !== client || skillsSeqRef.current !== seq) {
      return result.ok && result.value?.globalSkills
        ? { ok: true, value: result.value.globalSkills }
        : { ok: false, error: result.error?.message || "Failed to scan global skills." };
    }
    setSkillsLoading(false);
    if (!result.ok || !result.value?.globalSkills) {
      const error = result.error?.message || "Could not scan global skills on the host.";
      setSkillsError(error);
      return { ok: false, error };
    }
    setSkillsInventory(result.value.globalSkills);
    return { ok: true, value: result.value.globalSkills };
  }, [client]);

  // Automatically load the global skills inventory whenever the host settings feed becomes live.
  useEffect(() => {
    if (status === "live" && client) {
      void rescanGlobalSkills();
    }
  }, [status, client, rescanGlobalSkills]);

  const removeGlobalSkill = useCallback(
    async (name: string): Promise<HostActionOutcome<GlobalSkillsInventory>> => {
      if (!client) {
        const error = "Not connected to the GOAT host.";
        setSkillsError(error);
        return { ok: false, error };
      }
      const seq = ++skillsSeqRef.current;
      setSkillsLoading(true);
      setSkillsError(null);
      const result = await client.removeGlobalSkill(name);
      if (mountedClientRef.current !== client || skillsSeqRef.current !== seq) {
        return result.ok && result.value?.globalSkills
          ? { ok: true, value: result.value.globalSkills }
          : { ok: false, error: result.error?.message || "Failed to remove global skill." };
      }
      setSkillsLoading(false);
      if (!result.ok || !result.value?.globalSkills) {
        const error = result.error?.message || "Could not remove global skill on the host.";
        setSkillsError(error);
        return { ok: false, error };
      }
      setSkillsInventory(result.value.globalSkills);
      return { ok: true, value: result.value.globalSkills };
    },
    [client],
  );

  const saveSettings = useCallback(
    async (
      field: SkillsMcpSettingsField,
      patch: SkillsMcpSettingsPatch,
    ): Promise<HostActionOutcome> => {
      if (!client) {
        const error = "Not connected to the GOAT host.";
        setErrors((prev) => ({ ...prev, [field]: error }));
        return { ok: false, error };
      }
      const seq = (saveSeqRef.current[field] ?? 0) + 1;
      saveSeqRef.current[field] = seq;
      setSaving((prev) => ({ ...prev, [field]: true }));
      setErrors((prev) => {
        if (prev[field] === undefined) return prev;
        const next = { ...prev };
        delete next[field];
        return next;
      });
      const result = await client.command({
        type: "update_settings",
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
      if (mountedClientRef.current !== client || saveSeqRef.current[field] !== seq) {
        return result.ok
          ? { ok: true, value: undefined }
          : { ok: false, error: result.error?.message || "Could not save this setting." };
      }
      setSaving((prev) => ({ ...prev, [field]: false }));
      if (!result.ok) {
        const error = result.error?.message || "Could not save this setting on the host.";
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
      return { ok: true, value: undefined };
    },
    [client],
  );

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const upsertMcpServer = useCallback(
    async (name: string, server: McpServerInput): Promise<HostActionOutcome> => {
      if (!client) {
        return { ok: false, error: "Not connected to the GOAT host." };
      }
      const result = await client.upsertMcpServer(name, server);
      if (!result.ok) {
        return {
          ok: false,
          error: result.error?.message || "Could not save MCP server on the host.",
        };
      }
      if (!mountedRef.current || mountedClientRef.current !== client) {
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
    },
    [client],
  );

  const removeMcpServer = useCallback(
    async (name: string): Promise<HostActionOutcome> => {
      if (!client) {
        return { ok: false, error: "Not connected to the GOAT host." };
      }
      const result = await client.removeMcpServer(name);
      if (!result.ok) {
        return {
          ok: false,
          error: result.error?.message || "Could not remove MCP server on the host.",
        };
      }
      if (!mountedRef.current || mountedClientRef.current !== client) {
        return { ok: true, value: undefined };
      }
      setLiveSettings((prev) => {
        if (!prev) return prev;
        const nextServers = { ...prev.mcpServers };
        delete nextServers[name];
        return { ...prev, mcpServers: nextServers };
      });
      return { ok: true, value: undefined };
    },
    [client],
  );

  return {
    settings: liveSettings ?? DEFAULT_HOST_SETTINGS,
    status,
    externalMcpInjectionEnabled,
    saving,
    errors,
    skillsInventory,
    skillsLoading,
    skillsError,
    saveSettings,
    upsertMcpServer,
    removeMcpServer,
    rescanGlobalSkills,
    removeGlobalSkill,
  };
}
