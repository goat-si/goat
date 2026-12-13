// Host adapter for Settings > Channels (unified Slack, Discord, and Telegram): drives the
// `bot_channel` command (one tagged `BotChannelOp` per call) behind `host_status.botChannels`.
// Write-only credentials go out only on `configure_byob` / `complete_oauth` and never come back.
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type {
  BotChannelOp,
  BotChannelResult,
  ChannelAuthMode,
  ChannelBotBinding,
  ChannelConnectionConfig,
  ChannelCredentialsInput,
  ChannelLinkCodeView,
  ChannelLinkedUserView,
  ChannelOAuthStartResult,
  ChannelPingView,
  ChannelPlatform,
  ChannelScope,
  ChannelScopeOption,
  RuntimeMode,
} from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { CommandResult } from "../host/wire.ts";
import { webT } from "../i18n/index.ts";

export type BotChannelHostState =
  | { readonly kind: "ready"; readonly connections: readonly ChannelConnectionConfig[] }
  | { readonly kind: "unavailable"; readonly message?: string | undefined }
  | { readonly kind: "disconnected" }
  | { readonly kind: "error"; readonly message: string };

export interface BotChannelConnectionSnapshot {
  readonly connection: ChannelConnectionConfig;
  readonly linkedUsers: readonly ChannelLinkedUserView[];
}

export interface BotChannelConfigureByobInput {
  readonly platform: ChannelPlatform;
  readonly connectionId?: string | undefined;
  readonly enabled: boolean;
  readonly authMode?: ChannelAuthMode | undefined;
  readonly unlinkedRuntimeModeCeiling?: RuntimeMode | undefined;
  readonly channelScope?: ChannelScope | undefined;
  readonly allowedScopeIds?: readonly string[] | undefined;
  readonly botBindings?: readonly ChannelBotBinding[] | undefined;
  readonly credentials?: ChannelCredentialsInput | undefined;
}

export interface BotChannelUpdateRoutingInput {
  readonly platform: ChannelPlatform;
  readonly connectionId: string;
  readonly enabled?: boolean | undefined;
  readonly authMode?: ChannelAuthMode | undefined;
  readonly unlinkedRuntimeModeCeiling?: RuntimeMode | undefined;
  readonly channelScope?: ChannelScope | undefined;
  readonly allowedScopeIds?: readonly string[] | undefined;
  readonly botBindings?: readonly ChannelBotBinding[] | undefined;
}

export interface BotChannelHostPort {
  load(platform?: ChannelPlatform): Promise<BotChannelHostState>;
  listConnections(platform?: ChannelPlatform): Promise<readonly ChannelConnectionConfig[]>;
  getConnection(platform: ChannelPlatform, connectionId: string): Promise<BotChannelConnectionSnapshot>;
  startOAuth(input: {
    readonly platform: ChannelPlatform;
    readonly connectionId?: string | undefined;
    readonly targetBotId?: string | undefined;
    readonly callbackOrigin?: string | undefined;
    readonly clientSurface?: string | undefined;
  }): Promise<ChannelOAuthStartResult>;
  completeOAuth(input: {
    readonly platform: ChannelPlatform;
    readonly state: string;
    readonly handoffCode: string;
  }): Promise<BotChannelConnectionSnapshot>;
  configureByob(input: BotChannelConfigureByobInput): Promise<BotChannelConnectionSnapshot>;
  updateRouting(input: BotChannelUpdateRoutingInput): Promise<BotChannelConnectionSnapshot>;
  testPing(platform: ChannelPlatform, connectionId: string): Promise<{
    readonly ping: ChannelPingView;
    readonly connection?: ChannelConnectionConfig | undefined;
  }>;
  reconnect(platform: ChannelPlatform, connectionId: string): Promise<BotChannelConnectionSnapshot>;
  disconnect(platform: ChannelPlatform, connectionId: string): Promise<BotChannelConnectionSnapshot>;
  removeConnection(platform: ChannelPlatform, connectionId: string): Promise<{
    readonly connectionId: string;
    readonly remoteRevokeWarning?: string | undefined;
  }>;
  issueLinkCode(platform: ChannelPlatform, connectionId: string): Promise<ChannelLinkCodeView>;
  unlinkUser(platform: ChannelPlatform, connectionId: string, externalUserId: string): Promise<BotChannelConnectionSnapshot>;
  listScopes(platform: ChannelPlatform, connectionId: string): Promise<readonly ChannelScopeOption[]>;
}

const CAPABILITY_PROBE_TIMEOUT_MS = 1_500;
/** OAuth completion, BYOB verification, and pings talk to upstream platform APIs. */
const BOT_CHANNEL_COMMAND_TIMEOUT_MS = 45_000;

/** Hostnames that name this machine (as `URL.hostname` spells them): the host's loopback callback reaches them. */
function isThisMachineHostname(host: string): boolean {
  const name = host.endsWith(".") ? host.slice(0, -1) : host;
  return (
    name === "localhost" ||
    name.endsWith(".localhost") ||
    /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(name) ||
    name === "[::1]" ||
    /^\[::ffff:7f[0-9a-f]{2}:[0-9a-f]{1,4}\]$/.test(name)
  );
}

/**
 * The Slack/Discord OAuth callback this page asks the host for:
 * - a loopback page (`http://127.0.0.1:<port>`, `http://localhost:<port>`, `http://[::1]:<port>`, port
 *   1024..65535) gets its own origin;
 * - Desktop shells (`null`, `app://-`, `file://`, `goat2://app`) and unusable loopback origins get `undefined`,
 *   so the host uses its own loopback callback (same machine);
 * - any other http(s) page (Hosted Web `https://*.trygoat.ai`, a LAN or tailnet address) gets `"manual"`: that
 *   browser may be on another device and cannot reach the host's loopback, so the bridge shows a one-time
 *   handoff code to paste into the pending banner (#5552).
 */
export function resolveWebOAuthCallbackOrigin(rawOrigin?: string | null): string | undefined {
  const candidate = (rawOrigin ?? (typeof window !== "undefined" ? window.location.origin : "")).trim();
  if (!candidate || candidate === "null") return undefined;
  let parsed: URL;
  try {
    parsed = new URL(candidate);
  } catch {
    return undefined;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return undefined;
  const host = parsed.hostname.toLowerCase();
  if (!isThisMachineHostname(host)) return "manual";
  if (host !== "127.0.0.1" && host !== "localhost" && host !== "[::1]") return undefined;
  if (parsed.protocol !== "http:" || parsed.username || parsed.password || parsed.search || parsed.hash) {
    return undefined;
  }
  if (!/^\d+$/.test(parsed.port)) return undefined;
  const port = Number.parseInt(parsed.port, 10);
  if (!Number.isInteger(port) || port < 1024 || port > 65535) return undefined;
  return `${parsed.protocol}//${host}:${port}`;
}

/** Resolves with the host's `botChannels` flag (false when absent, as older hosts send). */
export function probeBotChannelsSupport(client: HostClient): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    let settled = false;
    let stop: (() => void) | null = null;
    const finish = (supported: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      stop?.();
      stop = null;
      resolve(supported);
    };
    const timer = setTimeout(() => finish(false), CAPABILITY_PROBE_TIMEOUT_MS);
    try {
      stop = client.watchHostStatus((status) => {
        if (status !== null) finish(status.botChannels === true);
      });
      if (settled) {
        stop();
        stop = null;
      }
    } catch {
      finish(false);
    }
  });
}

class BotChannelCommandError extends Error {
  readonly unavailable: boolean;
  constructor(message: string, unavailable: boolean) {
    super(message);
    this.unavailable = unavailable;
  }
}

function resultOf(result: CommandResult): BotChannelResult {
  if (!result.ok) {
    const reason = result.error?.reason ?? "";
    const unavailable =
      reason === "not_available" || reason === "not_connected" || reason === "bad_frame" || reason === "unsupported";
    throw new BotChannelCommandError(result.error?.message || webT("settings.channels.host.requestFailed"), unavailable);
  }
  const value = result.value?.botChannel;
  if (value === undefined) {
    throw new BotChannelCommandError(webT("settings.channels.host.noAnswer"), true);
  }
  return value;
}

function expectConnection(result: BotChannelResult): BotChannelConnectionSnapshot {
  if (result.kind !== "connection") {
    throw new Error(webT("settings.channels.host.unexpectedReply"));
  }
  return { connection: result.connection, linkedUsers: result.linkedUsers };
}

export function createBotChannelHostPort(client: HostClient): BotChannelHostPort {
  const send = async (request: BotChannelOp): Promise<BotChannelResult> =>
    resultOf(await client.command({ type: "bot_channel", request }, undefined, { timeoutMs: BOT_CHANNEL_COMMAND_TIMEOUT_MS }));

  return {
    async load(platform) {
      if (client.getSnapshot().connection !== "open") return { kind: "disconnected" };
      if (!(await probeBotChannelsSupport(client))) return { kind: "unavailable" };
      try {
        const result = await send({ op: "list_connections", ...(platform ? { platform } : {}) });
        if (result.kind !== "connections") {
          return { kind: "error", message: webT("settings.channels.host.unexpectedReply") };
        }
        return { kind: "ready", connections: result.connections };
      } catch (error: unknown) {
        if (error instanceof BotChannelCommandError && error.unavailable) {
          return { kind: "unavailable", message: error.message };
        }
        return {
          kind: "error",
          message: error instanceof Error ? error.message : webT("settings.channels.host.loadFailed"),
        };
      }
    },
    async listConnections(platform) {
      const result = await send({ op: "list_connections", ...(platform ? { platform } : {}) });
      if (result.kind !== "connections") throw new Error(webT("settings.channels.host.unexpectedReply"));
      return result.connections;
    },
    async getConnection(platform, connectionId) {
      return expectConnection(await send({ op: "get_connection", platform, connectionId }));
    },
    async startOAuth(input) {
      const result = await send({
        op: "start_oauth",
        platform: input.platform,
        ...(input.connectionId ? { connectionId: input.connectionId } : {}),
        ...(input.targetBotId ? { targetBotId: input.targetBotId } : {}),
        ...(input.callbackOrigin ? { callbackOrigin: input.callbackOrigin } : {}),
        ...(input.clientSurface ? { clientSurface: input.clientSurface } : {}),
      });
      if (result.kind !== "oauth_start") throw new Error(webT("settings.channels.host.unexpectedReply"));
      return result.oauthStart;
    },
    async completeOAuth(input) {
      return expectConnection(
        await send({
          op: "complete_oauth",
          platform: input.platform,
          state: input.state,
          handoffCode: input.handoffCode,
        }),
      );
    },
    async configureByob(input) {
      return expectConnection(
        await send({
          op: "configure_byob",
          platform: input.platform,
          ...(input.connectionId ? { connectionId: input.connectionId } : {}),
          enabled: input.enabled,
          ...(input.authMode ? { authMode: input.authMode } : {}),
          ...(input.unlinkedRuntimeModeCeiling ? { unlinkedRuntimeModeCeiling: input.unlinkedRuntimeModeCeiling } : {}),
          ...(input.channelScope ? { channelScope: input.channelScope } : {}),
          ...(input.allowedScopeIds ? { allowedScopeIds: [...input.allowedScopeIds] } : {}),
          ...(input.botBindings ? { botBindings: input.botBindings.map((b) => ({ ...b })) } : {}),
          ...(input.credentials ? { credentials: input.credentials } : {}),
        }),
      );
    },
    async updateRouting(input) {
      return expectConnection(
        await send({
          op: "update_routing",
          platform: input.platform,
          connectionId: input.connectionId,
          ...(input.enabled !== undefined ? { enabled: input.enabled } : {}),
          ...(input.authMode ? { authMode: input.authMode } : {}),
          ...(input.unlinkedRuntimeModeCeiling ? { unlinkedRuntimeModeCeiling: input.unlinkedRuntimeModeCeiling } : {}),
          ...(input.channelScope ? { channelScope: input.channelScope } : {}),
          ...(input.allowedScopeIds ? { allowedScopeIds: [...input.allowedScopeIds] } : {}),
          ...(input.botBindings ? { botBindings: input.botBindings.map((b) => ({ ...b })) } : {}),
        }),
      );
    },
    async testPing(platform, connectionId) {
      const result = await send({ op: "test_ping", platform, connectionId });
      if (result.kind !== "ping") throw new Error(webT("settings.channels.host.unexpectedReply"));
      return { ping: result.ping, ...(result.connection ? { connection: result.connection } : {}) };
    },
    async reconnect(platform, connectionId) {
      return expectConnection(await send({ op: "reconnect", platform, connectionId }));
    },
    async disconnect(platform, connectionId) {
      return expectConnection(await send({ op: "disconnect", platform, connectionId }));
    },
    async removeConnection(platform, connectionId) {
      const result = await send({ op: "remove_connection", platform, connectionId });
      if (result.kind !== "removed") throw new Error(webT("settings.channels.host.unexpectedReply"));
      return {
        connectionId: result.connectionId,
        ...(result.remoteRevokeWarning ? { remoteRevokeWarning: result.remoteRevokeWarning } : {}),
      };
    },
    async issueLinkCode(platform, connectionId) {
      const result = await send({ op: "issue_link_code", platform, connectionId });
      if (result.kind !== "link_code") throw new Error(webT("settings.channels.host.unexpectedReply"));
      return result.linkCode;
    },
    async unlinkUser(platform, connectionId, externalUserId) {
      return expectConnection(await send({ op: "unlink_user", platform, connectionId, externalUserId }));
    },
    async listScopes(platform, connectionId) {
      const result = await send({ op: "list_scopes", platform, connectionId });
      if (result.kind !== "scopes") throw new Error(webT("settings.channels.host.unexpectedReply"));
      return result.scopes;
    },
  };
}

const NO_SUBSCRIBE = () => () => {};

function connectionOf(client: HostClient | null): () => string {
  return () => client?.getSnapshot().connection ?? "closed";
}

export interface UseBotChannelsHostResult {
  readonly state: BotChannelHostState | null;
  readonly port: BotChannelHostPort | null;
  readonly upsertConnection: (connection: ChannelConnectionConfig) => void;
  readonly removeFromState: (connectionId: string) => void;
  readonly retry: () => void;
}

const TRANSITIONAL_REFRESH_MS = 2_000;

function hasTransitionalConnection(state: BotChannelHostState): boolean {
  return (
    state.kind === "ready" &&
    state.connections.some((c) => c.status === "connecting" || c.status === "reconnecting")
  );
}

/**
 * Shared hook loading unified bot channel connections (`slack`, `discord`, `telegram`) from the host.
 * A single effect serves both the overview and the per-platform detail pages.
 */
export function useBotChannelsHost(override: BotChannelHostPort | null | undefined): UseBotChannelsHostResult {
  const client = useOptionalHostClient();
  const connection = useSyncExternalStore(client ? client.subscribe : NO_SUBSCRIBE, connectionOf(client));
  const port = override !== undefined ? override : client ? createBotChannelHostPort(client) : null;
  const [state, setState] = useState<BotChannelHostState | null>(null);
  const [attempt, setAttempt] = useState(0);
  const mutationEpochRef = useRef(0);

  // ratchet-allow react-effect-hooks -- loads unified bot channel connections when the host client, connection or retry changes, and refreshes while any connection is connecting/reconnecting
  useEffect(() => {
    const loader = override !== undefined ? override : client ? createBotChannelHostPort(client) : null;
    if (!loader) {
      setState({ kind: "unavailable" });
      return;
    }
    if (override === undefined && connection !== "open") {
      setState({ kind: "disconnected" });
      return;
    }
    let live = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const runLoad = async () => {
      const epochAtStart = mutationEpochRef.current;
      const next = await loader.load();
      if (!live || mutationEpochRef.current !== epochAtStart) return;
      setState(next);
      if (hasTransitionalConnection(next)) {
        timer = setTimeout(() => {
          timer = null;
          if (live) void runLoad();
        }, TRANSITIONAL_REFRESH_MS);
      }
    };
    void runLoad();
    return () => {
      live = false;
      if (timer !== null) clearTimeout(timer);
    };
  }, [client, override, connection, attempt]);

  return {
    state,
    port,
    upsertConnection: (updated) => {
      mutationEpochRef.current += 1;
      setState((current) => {
        if (!current || current.kind !== "ready") {
          return { kind: "ready", connections: [updated] };
        }
        const idx = current.connections.findIndex((c) => c.connectionId === updated.connectionId);
        if (idx < 0) return { kind: "ready", connections: [...current.connections, updated] };
        const next = [...current.connections];
        next[idx] = updated;
        return { kind: "ready", connections: next };
      });
    },
    removeFromState: (connectionId) => {
      mutationEpochRef.current += 1;
      setState((current) => {
        if (!current || current.kind !== "ready") return current;
        return {
          kind: "ready",
          connections: current.connections.filter((c) => c.connectionId !== connectionId),
        };
      });
    },
    retry: () => setAttempt((n) => n + 1),
  };
}
