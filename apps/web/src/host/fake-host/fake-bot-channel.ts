// In-memory fake `bot_channel` answers for the demo host (messenger connections and sidecar slots).
// Bearer tokens stay in the sidecar store and are never copied onto a returned view.
import type {
  BotChannelOp,
  BotChannelResult,
  ChannelConnectionConfig,
  ChannelLinkedUserView,
  ChannelPlatform,
  ChannelScopeOption,
} from "@goat2/contracts-rs";
import { runFakeSidecarSlotOp } from "./fake-sidecar-slots.ts";

interface FakeBotChannelStore {
  seq: number;
  connections: ChannelConnectionConfig[];
  linkedUsers: Map<string, ChannelLinkedUserView[]>;
  pendingOAuth: Map<string, { platform: ChannelPlatform; connectionId?: string }>;
}
const fakeBotChannelStores = new WeakMap<object, FakeBotChannelStore>();
const makeFakeConn = (p: ChannelPlatform, id: string, name: string, scopeId: string, handle: string, mode: "oauthManaged" | "byob" = "oauthManaged"): ChannelConnectionConfig => ({
  connectionId: id, platform: p, mode, enabled: true, status: "connected", displayName: name, externalScopeId: scopeId, botHandle: handle,
  hasAppToken: mode === "byob" && p === "slack", hasBotToken: true, hasUserToken: false, hasSigningSecret: false, hasPublicKey: false,
  authMode: "linked", unlinkedRuntimeModeCeiling: "full-access", channelScope: "all", allowedScopeIds: [], botBindings: [],
  attachmentCapability: { inboundDirect: p !== "telegram" || mode === "byob", outboundDirect: p === "slack" || mode === "byob" },
});
function fakeBotChannelStore(host: object): FakeBotChannelStore {
  let store = fakeBotChannelStores.get(host);
  if (!store) {
    const slack = { ...makeFakeConn("slack", "slack-ws-acme", "Acme Engineering", "T01ACMEENG", "@goat-acme"), botBindings: [{ scopeId: "C01DEPLOY", botId: "main", label: "#deployments" }] };
    const discord = makeFakeConn("discord", "discord-srv-labs", "GOAT Labs Server", "118293847561029384", "GOAT#0001");
    store = {
      seq: 4, connections: [slack, discord], pendingOAuth: new Map(),
      linkedUsers: new Map([
        ["slack-ws-acme", [{ externalUserId: "U01JUN", externalScopeId: "T01ACMEENG", goatAccountId: "acct_demo", linkedAt: "2026-12-10T09:00:00Z", displayName: "Jun" }]],
        ["discord-srv-labs", [{ externalUserId: "998877665544332211", externalScopeId: "118293847561029384", goatAccountId: "acct_demo", linkedAt: "2026-12-10T09:15:00Z", displayName: "jun.dev" }]],
      ]),
    };
    fakeBotChannelStores.set(host, store);
  }
  return store;
}
function fakeChannelScopes(platform: ChannelPlatform): ChannelScopeOption[] {
  switch (platform) {
    case "slack":
      return [{ id: "C01DEPLOY", name: "deployments", isPrivate: false, isMember: true, kind: "channel" }, { id: "C02ENGCORE", name: "eng-core", isPrivate: false, isMember: true, kind: "channel" }];
    case "discord":
      return [{ id: "120000000000000001", name: "bot-ops", isPrivate: false, isMember: true, kind: "text" }, { id: "120000000000000002", name: "incidents", isPrivate: true, isMember: true, kind: "text" }];
    case "telegram":
      return [{ id: "-1001928374650", name: "GOAT Ops Group", isPrivate: true, isMember: true, kind: "supergroup" }];
    case "sidecar":
      return [];
  }
}
export function runFakeBotChannelOp(host: object, request: BotChannelOp, now: string): BotChannelResult {
  if (
    request.op === "list_sidecar_slots" ||
    request.op === "upsert_sidecar_slot" ||
    request.op === "reconnect_sidecar_slot" ||
    request.op === "stop_and_restart_sidecar_slot" ||
    request.op === "remove_sidecar_slot"
  ) {
    return runFakeSidecarSlotOp(host, request);
  }
  const store = fakeBotChannelStore(host);
  const find = (id: string) => store.connections.find((c) => c.connectionId === id);
  const upsert = (conn: ChannelConnectionConfig) => {
    const idx = store.connections.findIndex((c) => c.connectionId === conn.connectionId);
    if (idx >= 0) store.connections[idx] = conn; else store.connections.push(conn);
  };
  switch (request.op) {
    case "list_connections":
      if (request.platform === "sidecar") return { kind: "connections", connections: [] };
      return { kind: "connections", connections: request.platform ? store.connections.filter((c) => c.platform === request.platform) : [...store.connections] };
    case "get_connection": {
      const conn = find(request.connectionId) ?? store.connections[0];
      if (!conn) throw new Error("Channel connection not found.");
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "start_oauth": {
      if (request.platform === "sidecar") throw new Error("A sidecar slot is not a channel connection.");
      const state = `st_${request.platform}_${++store.seq}`;
      store.pendingOAuth.set(state, { platform: request.platform, ...(request.connectionId ? { connectionId: request.connectionId } : {}) });
      const authorizeUrl = request.platform === "telegram" ? `https://t.me/trygoat_ai_bot?start=${state}` : `https://auth.trygoat.ai/channels/${request.platform}/authorize?state=${state}`;
      return { kind: "oauth_start", oauthStart: { authorizeUrl, state, expiresAtMs: Date.now() + 600_000, ...(request.platform === "telegram" ? { deepLinkBotHandle: "@trygoat_ai_bot" } : {}), manualHandoffSupported: true } };
    }
    case "complete_oauth": {
      if (request.platform === "sidecar") throw new Error("A sidecar slot is not a channel connection.");
      const pending = store.pendingOAuth.get(request.state);
      store.pendingOAuth.delete(request.state);
      const id = pending?.connectionId ?? `${request.platform}-oauth-${++store.seq}`;
      const existing = find(id);
      const name = request.platform === "slack" ? `Workspace #${store.seq}` : request.platform === "discord" ? `Discord Server #${store.seq}` : "@trygoat_ai_bot · Direct Chat";
      const scopeId = request.platform === "slack" ? `T0${store.seq}DEMO` : request.platform === "discord" ? `1182938475610${store.seq}` : `700100${store.seq}`;
      const handle = request.platform === "telegram" ? "@trygoat_ai_bot" : request.platform === "discord" ? "GOAT#0001" : "@goat";
      const conn: ChannelConnectionConfig = existing ? { ...existing, status: "connected", enabled: true } : makeFakeConn(request.platform, id, name, scopeId, handle);
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "configure_byob": {
      if (request.platform === "sidecar") throw new Error("A sidecar slot is not a channel connection.");
      const id = request.connectionId ?? `${request.platform}-byob-${++store.seq}`;
      const prev = find(id);
      const clear = request.credentials?.clearCredentials === true;
      const base = prev ?? makeFakeConn(request.platform, id, request.platform === "telegram" ? "@my_goat_bot" : request.platform === "discord" ? "Custom Discord Bot" : "Custom Slack App", `${request.platform}_byob_${store.seq}`, request.platform === "telegram" ? "@my_goat_bot" : "@goat", "byob");
      const conn: ChannelConnectionConfig = {
        ...base, mode: "byob", enabled: clear ? false : request.enabled, status: clear || !request.enabled ? "disabled" : "connected",
        hasAppToken: clear ? false : Boolean(request.credentials?.appToken || prev?.hasAppToken),
        hasBotToken: clear ? false : Boolean(request.credentials?.botToken || prev?.hasBotToken),
        hasUserToken: clear ? false : Boolean(request.credentials?.userToken || prev?.hasUserToken),
        hasSigningSecret: clear ? false : Boolean(request.credentials?.signingSecret || prev?.hasSigningSecret),
        hasPublicKey: clear ? false : Boolean(request.credentials?.publicKey || prev?.hasPublicKey),
        authMode: request.authMode ?? base.authMode, unlinkedRuntimeModeCeiling: request.unlinkedRuntimeModeCeiling ?? base.unlinkedRuntimeModeCeiling,
        channelScope: request.channelScope ?? base.channelScope, allowedScopeIds: request.allowedScopeIds ? [...request.allowedScopeIds] : base.allowedScopeIds,
        botBindings: request.botBindings ? request.botBindings.map((b) => ({ ...b })) : base.botBindings,
      };
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "update_routing": {
      const prev = find(request.connectionId);
      if (!prev) throw new Error("Channel connection not found.");
      const conn: ChannelConnectionConfig = {
        ...prev, ...(request.enabled !== undefined ? { enabled: request.enabled, status: request.enabled ? "connected" : "disabled" } : {}),
        ...(request.authMode ? { authMode: request.authMode } : {}), ...(request.unlinkedRuntimeModeCeiling ? { unlinkedRuntimeModeCeiling: request.unlinkedRuntimeModeCeiling } : {}),
        ...(request.channelScope ? { channelScope: request.channelScope } : {}), ...(request.allowedScopeIds ? { allowedScopeIds: [...request.allowedScopeIds] } : {}),
        ...(request.botBindings ? { botBindings: request.botBindings.map((b) => ({ ...b })) } : {}),
      };
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "test_ping": {
      const conn = find(request.connectionId);
      return { kind: "ping", ping: { ok: true, ready: true, status: conn?.status ?? "connected", message: "Connected", latencyMs: 18, ...(conn?.displayName ? { displayName: conn.displayName } : {}), ...(conn?.botHandle ? { botHandle: conn.botHandle } : {}) }, ...(conn ? { connection: conn } : {}) };
    }
    case "reconnect":
    case "disconnect": {
      const prev = find(request.connectionId);
      if (!prev) throw new Error("Channel connection not found.");
      const conn: ChannelConnectionConfig = { ...prev, enabled: request.op === "reconnect", status: request.op === "reconnect" ? "connected" : "disabled" };
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "remove_connection":
      store.connections = store.connections.filter((c) => c.connectionId !== request.connectionId);
      store.linkedUsers.delete(request.connectionId);
      return { kind: "removed", connectionId: request.connectionId };
    case "issue_link_code": {
      if (request.platform === "sidecar") throw new Error("A sidecar slot is not a channel connection.");
      const code = `G${String(++store.seq).padStart(3, "0")}-LINK`;
      const deepLinkUrl = request.platform === "telegram" ? `https://t.me/trygoat_ai_bot?start=${code}` : undefined;
      return { kind: "link_code", linkCode: { code, expiresAt: now, ...(deepLinkUrl ? { deepLinkUrl } : {}) } };
    }
    case "unlink_user": {
      const prev = find(request.connectionId);
      if (!prev) throw new Error("Channel connection not found.");
      const next = (store.linkedUsers.get(request.connectionId) ?? []).filter((u) => u.externalUserId !== request.externalUserId);
      store.linkedUsers.set(request.connectionId, next);
      return { kind: "connection", connection: prev, linkedUsers: next };
    }
    case "list_scopes":
      return { kind: "scopes", scopes: fakeChannelScopes(request.platform) };
  }
}
