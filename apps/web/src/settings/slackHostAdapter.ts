import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { botRows, type HostState } from "../host/store.ts";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { useWebT, webT as defaultWebT, type WebTranslationKey } from "../i18n/index.ts";
import {
  DEFAULT_SLACK_AUTH_MODE,
  DEFAULT_SLACK_UNLINKED_RUNTIME_MODE,
  errorMessageOf,
  type SlackAuthMode,
  type SlackBotBinding,
  type SlackBotOption,
  type SlackChannelScope,
  type SlackConnectionConfig,
  type SlackConnectionStatus,
  type SlackDeliveryError,
  type SlackLeaseState,
  type SlackLinkCodeResult,
  type SlackLinkedUser,
  type SlackPingResult,
  type SlackSettingsPageProps,
  type SlackSettingsSavePayload,
  type WebTranslate,
} from "./slackSettingsModel.ts";

export type SlackHostErrorKind = "disconnected" | "unavailable" | "error";

export interface SlackHostFailure {
  readonly ok: false;
  readonly kind: SlackHostErrorKind;
  readonly message?: string | undefined;
}

export type SlackSettingsLoadResult =
  | {
      readonly ok: true;
      readonly connection: SlackConnectionConfig | null;
      readonly connections: readonly SlackConnectionConfig[];
      readonly linkedUsers: readonly SlackLinkedUser[];
    }
  | SlackHostFailure;

export type SlackSettingsSaveResult =
  | {
      readonly ok: true;
      readonly connection: SlackConnectionConfig;
      readonly linkedUsers: readonly SlackLinkedUser[];
    }
  | SlackHostFailure;

export type SlackConnectionActionResult =
  | { readonly ok: true; readonly connection: SlackConnectionConfig }
  | SlackHostFailure;

export type SlackPingCommandResult =
  | { readonly ok: true; readonly result: SlackPingResult }
  | SlackHostFailure;

export type SlackLinkCodeCommandResult =
  | { readonly ok: true; readonly result: SlackLinkCodeResult }
  | SlackHostFailure;

export type SlackUnlinkCommandResult =
  | {
      readonly ok: true;
      readonly unlinked: boolean;
      readonly linkedUsers: readonly SlackLinkedUser[];
    }
  | SlackHostFailure;

export interface SlackSettingsHostAdapter {
  getSettings(connectionId?: string): Promise<SlackSettingsLoadResult>;
  saveSettings(payload: SlackSettingsSavePayload): Promise<SlackSettingsSaveResult>;
  testPing(connectionId?: string): Promise<SlackPingCommandResult>;
  reconnect(connectionId?: string): Promise<SlackConnectionActionResult>;
  disconnect(connectionId?: string): Promise<SlackConnectionActionResult>;
  generateLinkCode(connectionId?: string, goatAccountId?: string): Promise<SlackLinkCodeCommandResult>;
  unlinkUser(slackUserId: string, connectionId?: string): Promise<SlackUnlinkCommandResult>;
}

const VALID_AUTH_MODES: ReadonlySet<string> = new Set<SlackAuthMode>(["linked", "workspace"]);
const VALID_SCOPES: ReadonlySet<string> = new Set<SlackChannelScope>(["all", "listed"]);
const VALID_STATUSES: ReadonlySet<string> = new Set<SlackConnectionStatus>([
  "disabled",
  "connecting",
  "connected",
  "reconnecting",
  "error",
]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asCommandPayload(value: unknown): Record<string, unknown> | null {
  return isRecord(value) ? value : null;
}

function asNonEmptyString(value: unknown): string | undefined {
  return typeof value === "string" && value.trim().length > 0 ? value : undefined;
}

function asBoolean(value: unknown, fallback = false): boolean {
  return typeof value === "boolean" ? value : fallback;
}

function asFiniteNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function parseAuthMode(value: unknown): SlackAuthMode {
  return typeof value === "string" && VALID_AUTH_MODES.has(value)
    ? (value as SlackAuthMode)
    : DEFAULT_SLACK_AUTH_MODE;
}

function parseChannelScope(value: unknown): SlackChannelScope {
  return typeof value === "string" && VALID_SCOPES.has(value) ? (value as SlackChannelScope) : "all";
}

function parseConnectionStatus(value: unknown): SlackConnectionStatus {
  return typeof value === "string" && VALID_STATUSES.has(value)
    ? (value as SlackConnectionStatus)
    : "disabled";
}

function parseDeliveryError(raw: unknown): SlackDeliveryError | undefined {
  if (!isRecord(raw)) return undefined;
  const code = asNonEmptyString(raw.code);
  const at = asNonEmptyString(raw.at);
  if (!code || !at) return undefined;
  const channelId = asNonEmptyString(raw.channelId);
  return { code, at, ...(channelId !== undefined ? { channelId } : {}) };
}

function parseLeaseState(raw: unknown): SlackLeaseState | undefined {
  if (!isRecord(raw)) return undefined;
  const connectionId = asNonEmptyString(raw.connectionId);
  const leaseKey = asNonEmptyString(raw.leaseKey);
  const leaseSeq = asFiniteNumber(raw.leaseSeq);
  if (!connectionId || !leaseKey || leaseSeq === undefined) return undefined;
  const holderMachineId = asNonEmptyString(raw.holderMachineId);
  const acquiredAtMs = asFiniteNumber(raw.acquiredAtMs);
  const expiresAtMs = asFiniteNumber(raw.expiresAtMs);
  return {
    connectionId,
    leaseKey,
    ...(holderMachineId !== undefined ? { holderMachineId } : {}),
    leaseSeq,
    ...(acquiredAtMs !== undefined ? { acquiredAtMs } : {}),
    ...(expiresAtMs !== undefined ? { expiresAtMs } : {}),
    active: asBoolean(raw.active, false),
  };
}

function parseBotBindings(raw: unknown): SlackBotBinding[] {
  if (!Array.isArray(raw)) return [];
  const out: SlackBotBinding[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const channelId = asNonEmptyString(item.channelId);
    const botId = asNonEmptyString(item.botId);
    if (channelId && botId) out.push({ channelId, botId });
  }
  return out;
}

function parseStringArray(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const out: string[] = [];
  for (const item of raw) {
    const str = asNonEmptyString(item);
    if (str) out.push(str);
  }
  return out;
}

/**
 * Picks ONLY non-secret Slack connection metadata from a host reply so raw tokens can never enter UI state.
 */
export function parseSlackConnectionConfig(raw: unknown): SlackConnectionConfig | null {
  if (!isRecord(raw)) return null;
  const connectionId = asNonEmptyString(raw.connectionId);
  if (!connectionId) return null;
  const teamId = asNonEmptyString(raw.teamId);
  const botUserId = asNonEmptyString(raw.botUserId);
  const lastError = asNonEmptyString(raw.lastError);
  const lastDeliveryError = parseDeliveryError(raw.lastDeliveryError);
  const lease = parseLeaseState(raw.lease);
  const ceiling = asNonEmptyString(raw.unlinkedRuntimeModeCeiling) ?? DEFAULT_SLACK_UNLINKED_RUNTIME_MODE;
  return {
    connectionId,
    enabled: asBoolean(raw.enabled, false),
    hasAppToken: asBoolean(raw.hasAppToken, false),
    hasBotToken: asBoolean(raw.hasBotToken, false),
    hasSigningSecret: asBoolean(raw.hasSigningSecret, false),
    ...(teamId !== undefined ? { teamId } : {}),
    ...(botUserId !== undefined ? { botUserId } : {}),
    authMode: parseAuthMode(raw.authMode),
    unlinkedRuntimeModeCeiling: ceiling,
    channelScope: parseChannelScope(raw.channelScope),
    allowedChannelIds: parseStringArray(raw.allowedChannelIds),
    botBindings: parseBotBindings(raw.botBindings),
    status: parseConnectionStatus(raw.status),
    ...(lastError !== undefined ? { lastError } : {}),
    ...(lastDeliveryError !== undefined ? { lastDeliveryError } : {}),
    ...(lease !== undefined ? { lease } : {}),
  };
}

export function parseSlackLinkedUser(raw: unknown): SlackLinkedUser | null {
  if (!isRecord(raw)) return null;
  const slackUserId = asNonEmptyString(raw.slackUserId);
  const goatAccountId = asNonEmptyString(raw.goatAccountId);
  if (!slackUserId || !goatAccountId) return null;
  const displayName = asNonEmptyString(raw.displayName);
  const linkedAt = asNonEmptyString(raw.linkedAt);
  return {
    slackUserId,
    goatAccountId,
    ...(displayName !== undefined ? { displayName } : {}),
    ...(linkedAt !== undefined ? { linkedAt } : {}),
  };
}

function parseLinkedUsers(raw: unknown): SlackLinkedUser[] {
  if (!Array.isArray(raw)) return [];
  const out: SlackLinkedUser[] = [];
  for (const item of raw) {
    const parsed = parseSlackLinkedUser(item);
    if (parsed) out.push(parsed);
  }
  return out;
}

export function parseSlackPingResult(raw: unknown): SlackPingResult | null {
  if (!isRecord(raw) || typeof raw.ok !== "boolean") return null;
  const connectionId = asNonEmptyString(raw.connectionId);
  const status =
    typeof raw.status === "string" && VALID_STATUSES.has(raw.status)
      ? (raw.status as SlackConnectionStatus)
      : undefined;
  const latencyMs = asFiniteNumber(raw.latencyMs);
  const leaseSeq = raw.leaseSeq === null ? null : asFiniteNumber(raw.leaseSeq);
  const teamName = asNonEmptyString(raw.teamName);
  const botUserId = asNonEmptyString(raw.botUserId);
  const message = asNonEmptyString(raw.message);
  return {
    ok: raw.ok,
    ...(connectionId !== undefined ? { connectionId } : {}),
    ...(status !== undefined ? { status } : {}),
    ...(typeof raw.ready === "boolean" ? { ready: raw.ready } : {}),
    ...(typeof raw.hasAppToken === "boolean" ? { hasAppToken: raw.hasAppToken } : {}),
    ...(typeof raw.hasBotToken === "boolean" ? { hasBotToken: raw.hasBotToken } : {}),
    ...(typeof raw.hasSigningSecret === "boolean" ? { hasSigningSecret: raw.hasSigningSecret } : {}),
    ...(typeof raw.leaseActive === "boolean" ? { leaseActive: raw.leaseActive } : {}),
    ...(leaseSeq !== undefined ? { leaseSeq } : {}),
    ...(latencyMs !== undefined ? { latencyMs } : {}),
    ...(teamName !== undefined ? { teamName } : {}),
    ...(botUserId !== undefined ? { botUserId } : {}),
    ...(message !== undefined ? { message } : {}),
  };
}

export function parseSlackLinkCodeResult(raw: unknown): SlackLinkCodeResult | null {
  if (!isRecord(raw)) return null;
  const code = asNonEmptyString(raw.code);
  const expiresAt = asNonEmptyString(raw.expiresAt);
  if (!code || !expiresAt) return null;
  return { code, expiresAt };
}

function isUnsupportedCommand(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  const message = result.error?.message ?? "";
  return (
    code === "bad_frame" ||
    code === "unsupported" ||
    reason === "unsupported_command" ||
    reason === "not_available" ||
    reason === "bad_frame" ||
    /not a valid [a-z0-9_]+ frame/i.test(message) ||
    /unsupported command/i.test(message) ||
    /unknown command/i.test(message)
  );
}

function isDisconnectedResult(result: CommandResult): boolean {
  const reason = result.error?.reason ?? "";
  return reason === "not_connected" || reason === "disconnected";
}

function mapCommandFailure(result: CommandResult): SlackHostFailure {
  if (isDisconnectedResult(result)) {
    return {
      ok: false,
      kind: "disconnected",
      ...(result.error?.message ? { message: result.error.message } : {}),
    };
  }
  if (isUnsupportedCommand(result)) {
    return {
      ok: false,
      kind: "unavailable",
      ...(result.error?.message ? { message: result.error.message } : {}),
    };
  }
  return {
    ok: false,
    kind: "error",
    ...(result.error?.message ? { message: result.error.message } : {}),
  };
}

function sendSlackCommand(
  client: HostClient,
  payload: Readonly<Record<string, unknown>>,
): Promise<CommandResult> {
  return client.command(payload as unknown as CommandBody);
}

function isClientOpen(client: HostClient | null): client is HostClient {
  return client !== null && client.getSnapshot().connection === "open";
}

export const SLACK_STATUS_POLL_INTERVAL_MS = 15_000;

/**
 * Host WS RPC adapter for Slack settings.
 * Surfaces honest disconnected/unavailable/error states without ever faking persistence or leaking tokens.
 */
export function createHostSlackSettingsClient(
  client: HostClient | null,
  translate: WebTranslate = defaultWebT,
): SlackSettingsHostAdapter {
  const tr = translate;
  return {
    async getSettings(connectionId?: string): Promise<SlackSettingsLoadResult> {
      if (!isClientOpen(client)) return { ok: false, kind: "disconnected" };
      const result = await sendSlackCommand(client, {
        type: "slack_get_settings",
        ...(connectionId ? { connectionId } : {}),
      });
      if (!result.ok) return mapCommandFailure(result);
      const value = asCommandPayload(result.value);
      if (!value) return { ok: false, kind: "unavailable" };

      const connections: SlackConnectionConfig[] = [];
      if (Array.isArray(value.connections)) {
        for (const item of value.connections) {
          const parsed = parseSlackConnectionConfig(item);
          if (parsed) connections.push(parsed);
        }
      }
      const connection =
        value.connection === null
          ? null
          : parseSlackConnectionConfig(value.connection) ?? connections[0] ?? null;
      return { ok: true, connection, connections, linkedUsers: parseLinkedUsers(value.linkedUsers) };
    },

    async saveSettings(payload: SlackSettingsSavePayload): Promise<SlackSettingsSaveResult> {
      if (!isClientOpen(client)) return { ok: false, kind: "disconnected" };
      const result = await sendSlackCommand(client, {
        type: "slack_save_settings",
        ...(payload.connectionId ? { connectionId: payload.connectionId } : {}),
        enabled: payload.enabled,
        authMode: payload.authMode,
        unlinkedRuntimeModeCeiling: payload.unlinkedRuntimeModeCeiling,
        channelScope: payload.channelScope,
        allowedChannelIds: [...payload.allowedChannelIds],
        botBindings: payload.botBindings.map((item) => ({
          channelId: item.channelId,
          botId: item.botId,
        })),
        ...(payload.credentials ? { credentials: { ...payload.credentials } } : {}),
      });
      if (!result.ok) return mapCommandFailure(result);
      const value = asCommandPayload(result.value);
      if (!value) return { ok: false, kind: "error", message: tr("settings.slack.host.unexpectedResponse") };
      const connection = parseSlackConnectionConfig(value.connection);
      if (!connection) {
        return { ok: false, kind: "error", message: tr("settings.slack.host.unexpectedConnectionPayload") };
      }
      return { ok: true, connection, linkedUsers: parseLinkedUsers(value.linkedUsers) };
    },

    async testPing(connectionId?: string): Promise<SlackPingCommandResult> {
      if (!isClientOpen(client)) return { ok: false, kind: "disconnected" };
      const result = await sendSlackCommand(client, {
        type: "slack_test_ping",
        ...(connectionId ? { connectionId } : {}),
      });
      if (!result.ok) return mapCommandFailure(result);
      const parsed = parseSlackPingResult(result.value);
      if (!parsed) return { ok: false, kind: "error", message: tr("settings.slack.host.unexpectedPingResponse") };
      return { ok: true, result: parsed };
    },

    async reconnect(connectionId?: string): Promise<SlackConnectionActionResult> {
      if (!isClientOpen(client)) return { ok: false, kind: "disconnected" };
      const result = await sendSlackCommand(client, {
        type: "slack_reconnect",
        ...(connectionId ? { connectionId } : {}),
      });
      if (!result.ok) return mapCommandFailure(result);
      const value = asCommandPayload(result.value);
      const connection = value ? parseSlackConnectionConfig(value.connection) : null;
      if (!connection) {
        return { ok: false, kind: "error", message: tr("settings.slack.host.unexpectedConnectionPayload") };
      }
      return { ok: true, connection };
    },

    async disconnect(connectionId?: string): Promise<SlackConnectionActionResult> {
      if (!isClientOpen(client)) return { ok: false, kind: "disconnected" };
      const result = await sendSlackCommand(client, {
        type: "slack_disconnect",
        ...(connectionId ? { connectionId } : {}),
      });
      if (!result.ok) return mapCommandFailure(result);
      const value = asCommandPayload(result.value);
      const connection = value ? parseSlackConnectionConfig(value.connection) : null;
      if (!connection) {
        return { ok: false, kind: "error", message: tr("settings.slack.host.unexpectedConnectionPayload") };
      }
      return { ok: true, connection };
    },

    async generateLinkCode(connectionId?: string, goatAccountId?: string): Promise<SlackLinkCodeCommandResult> {
      if (!isClientOpen(client)) return { ok: false, kind: "disconnected" };
      const result = await sendSlackCommand(client, {
        type: "slack_generate_link_code",
        ...(connectionId ? { connectionId } : {}),
        ...(goatAccountId ? { goatAccountId } : {}),
      });
      if (!result.ok) return mapCommandFailure(result);
      const parsed = parseSlackLinkCodeResult(result.value);
      if (!parsed) {
        return { ok: false, kind: "error", message: tr("settings.slack.host.unexpectedLinkCodeResponse") };
      }
      return { ok: true, result: parsed };
    },

    async unlinkUser(slackUserId: string, connectionId?: string): Promise<SlackUnlinkCommandResult> {
      if (!isClientOpen(client)) return { ok: false, kind: "disconnected" };
      const result = await sendSlackCommand(client, {
        type: "slack_unlink_user",
        ...(connectionId ? { connectionId } : {}),
        slackUserId,
      });
      if (!result.ok) return mapCommandFailure(result);
      const value = asCommandPayload(result.value);
      if (!value) return { ok: false, kind: "error", message: tr("settings.slack.host.unexpectedResponse") };
      return {
        ok: true,
        unlinked: asBoolean(value.unlinked, true),
        linkedUsers: parseLinkedUsers(value.linkedUsers),
      };
    },
  };
}

const NOOP_SUBSCRIBE = () => () => {};

function failureMessage(
  failure: SlackHostFailure,
  fallbackKey: WebTranslationKey,
  webT: WebTranslate,
): string {
  if (failure.message && failure.message.trim().length > 0) return failure.message.trim();
  if (failure.kind === "disconnected") return webT("settings.slack.host.disconnected");
  if (failure.kind === "unavailable") return webT("settings.slack.host.unavailable");
  return webT(fallbackKey);
}

export interface UseHostSlackSettingsOptions extends Partial<SlackSettingsPageProps> {
  readonly adapter?: SlackSettingsHostAdapter | undefined;
  readonly onConnectionUpdated?: ((connection: SlackConnectionConfig | null) => void) | undefined;
}

/**
 * Host-connected controller hook for SlackSettingsMain.
 * Connects to HostClient WS RPCs (or injected adapter) and derives bot options from host state.
 */
export function useHostSlackSettings(options: UseHostSlackSettingsOptions): SlackSettingsPageProps {
  const { adapter: injectedAdapter, onConnectionUpdated, ...pageProps } = options;
  const webT = useWebT();
  const hostClient = useOptionalHostClient();

  const hostConnection = useSyncExternalStore(
    hostClient ? hostClient.subscribe : NOOP_SUBSCRIBE,
    () => (hostClient ? hostClient.getSnapshot().connection : "none"),
    () => "none",
  );
  const hostState: HostState | null = useSyncExternalStore(
    hostClient ? hostClient.subscribe : NOOP_SUBSCRIBE,
    () => (hostClient ? hostClient.getSnapshot().state : null),
    () => null,
  );

  const hasHostBinding = injectedAdapter !== undefined || hostClient !== null;
  const controlledConfig = pageProps.config !== undefined;

  const [loadedConfig, setLoadedConfig] = useState<SlackConnectionConfig | null>(null);
  const [loadedLinkedUsers, setLoadedLinkedUsers] = useState<readonly SlackLinkedUser[]>([]);
  const [loading, setLoading] = useState<boolean>(() => hasHostBinding && !controlledConfig);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState<number>(0);

  const mutationVersionRef = useRef<number>(0);
  const activeMutationsRef = useRef<number>(0);
  const onConnectionUpdatedRef = useRef(onConnectionUpdated);
  onConnectionUpdatedRef.current = onConnectionUpdated;
  const webTRef = useRef<WebTranslate>(webT);
  webTRef.current = webT;

  const activeAdapter = injectedAdapter ?? createHostSlackSettingsClient(hostClient, webT);

  // oxlint-disable-next-line goat/react-effect-budget -- synchronizes Slack settings and polls live connection status from HostClient WS RPC
  useEffect(() => {
    const translate: WebTranslate = (key, params) => webTRef.current(key, params);
    if (!hasHostBinding || controlledConfig) return;
    if (!injectedAdapter && hostConnection !== "open") {
      if (hostConnection === "connecting") {
        setLoading(true);
        setLoadError(null);
      } else {
        setLoading(false);
        setLoadError(translate("settings.slack.host.disconnected"));
      }
      return;
    }

    let active = true;
    let inFlight = false;
    let pollId: ReturnType<typeof globalThis.setInterval> | null = null;
    const clientAdapter = injectedAdapter ?? createHostSlackSettingsClient(hostClient, translate);

    const stopPolling = () => {
      if (pollId !== null) {
        globalThis.clearInterval(pollId);
        pollId = null;
      }
    };

    const fetchSettings = (isBackground: boolean) => {
      if (!active || inFlight) return;
      if (isBackground && activeMutationsRef.current > 0) return;
      inFlight = true;
      const startedVersion = mutationVersionRef.current;
      if (!isBackground) {
        setLoading(true);
        setLoadError(null);
      }
      void clientAdapter
        .getSettings()
        .then((res) => {
          if (!active) return;
          if (isBackground && startedVersion !== mutationVersionRef.current) return;
          if (res.ok) {
            setLoadedConfig(res.connection);
            setLoadedLinkedUsers(res.linkedUsers);
            setLoadError(null);
            onConnectionUpdatedRef.current?.(res.connection);
          } else {
            if (res.kind === "unavailable") stopPolling();
            if (!isBackground) {
              setLoadError(failureMessage(res, "settings.slack.host.loadFallback", translate));
            }
          }
        })
        .catch((error: unknown) => {
          if (!active) return;
          if (!isBackground) {
            setLoadError(errorMessageOf(error, translate("settings.slack.host.loadFallback")));
          }
        })
        .finally(() => {
          inFlight = false;
          if (active && !isBackground) setLoading(false);
        });
    };

    fetchSettings(false);
    pollId = globalThis.setInterval(() => {
      if (!active || inFlight) return;
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      fetchSettings(true);
    }, SLACK_STATUS_POLL_INTERVAL_MS);

    return () => {
      active = false;
      stopPolling();
    };
  }, [hasHostBinding, controlledConfig, injectedAdapter, hostClient, hostConnection, reloadNonce]);

  const derivedBots: SlackBotOption[] | undefined =
    pageProps.availableBots !== undefined
      ? [...pageProps.availableBots]
      : hostState
        ? botRows(hostState).map((row) => ({ id: row.botId, name: row.name }))
        : undefined;

  if (!hasHostBinding || controlledConfig) {
    return { ...pageProps, config: pageProps.config ?? null, availableBots: derivedBots };
  }

  const runMutation = async <T,>(fn: () => Promise<T>): Promise<T> => {
    mutationVersionRef.current += 1;
    activeMutationsRef.current += 1;
    try {
      return await fn();
    } finally {
      activeMutationsRef.current = Math.max(0, activeMutationsRef.current - 1);
    }
  };

  const handleSave = async (payload: SlackSettingsSavePayload): Promise<void> => {
    const res = await runMutation(() => activeAdapter.saveSettings(payload));
    if (!res.ok) throw new Error(failureMessage(res, "settings.slack.save.saveError", webT));
    setLoadedConfig(res.connection);
    setLoadedLinkedUsers(res.linkedUsers);
    onConnectionUpdated?.(res.connection);
  };

  const handleTestPing = async (connectionId: string): Promise<SlackPingResult> => {
    const res = await activeAdapter.testPing(connectionId);
    if (!res.ok) throw new Error(failureMessage(res, "settings.slack.action.pingFallbackError", webT));
    return res.result;
  };

  const handleReconnect = async (connectionId: string): Promise<void> => {
    const res = await runMutation(() => activeAdapter.reconnect(connectionId));
    if (!res.ok) throw new Error(failureMessage(res, "settings.slack.action.reconnectFallbackError", webT));
    setLoadedConfig(res.connection);
    onConnectionUpdated?.(res.connection);
  };

  const handleDisconnect = async (connectionId: string): Promise<void> => {
    const res = await runMutation(() => activeAdapter.disconnect(connectionId));
    if (!res.ok) throw new Error(failureMessage(res, "settings.slack.action.disconnectFallbackError", webT));
    setLoadedConfig(res.connection);
    onConnectionUpdated?.(res.connection);
  };

  const handleGenerateLinkCode = async (connectionId: string): Promise<SlackLinkCodeResult> => {
    const res = await activeAdapter.generateLinkCode(connectionId);
    if (!res.ok) throw new Error(failureMessage(res, "settings.slack.linking.generateError", webT));
    return res.result;
  };

  const handleUnlinkUser = async (connectionId: string, slackUserId: string): Promise<void> => {
    const res = await runMutation(() => activeAdapter.unlinkUser(slackUserId, connectionId));
    if (!res.ok) {
      if (res.message && res.message.trim().length > 0) throw new Error(res.message.trim());
      if (res.kind === "disconnected") throw new Error(webT("settings.slack.host.disconnected"));
      if (res.kind === "unavailable") throw new Error(webT("settings.slack.host.unavailable"));
      throw new Error(webT("settings.slack.linking.unlinkError", { slackUserId }));
    }
    setLoadedLinkedUsers(res.linkedUsers);
  };

  return {
    ...pageProps,
    config: loadedConfig,
    loading: pageProps.loading ?? loading,
    loadError: pageProps.loadError !== undefined ? pageProps.loadError : loadError,
    availableBots: derivedBots,
    linkedUsers: pageProps.linkedUsers ?? loadedLinkedUsers,
    onSave: pageProps.onSave ?? handleSave,
    onTestPing: pageProps.onTestPing ?? handleTestPing,
    onReconnect: pageProps.onReconnect ?? handleReconnect,
    onDisconnect: pageProps.onDisconnect ?? handleDisconnect,
    onGenerateLinkCode: pageProps.onGenerateLinkCode ?? handleGenerateLinkCode,
    onUnlinkUser: pageProps.onUnlinkUser ?? handleUnlinkUser,
    onRetryLoad: pageProps.onRetryLoad ?? (() => setReloadNonce((n) => n + 1)),
  };
}
