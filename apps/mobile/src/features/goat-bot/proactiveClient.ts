import { mobilePoolObserver } from "./mobilePoolOwner";
import {
  type HostStatus,
  buildProactiveActionFrame,
  DEFAULT_PROACTIVE_BOT_SETTINGS,
  extractProactiveStatusFromFrame,
  sha256HexUtf8,
} from "@goat2/client";
import { MAIN_BOT_ID, type EnvironmentId } from "@goat2/contracts";
import type * as Socket from "effect/socket/Socket";
import { useSyncExternalStore } from "react";

import { uuidv4 } from "../../lib/uuid";

/** GOAT 2 host stores the main bot under `"goat"` while mobile client-runtime normalizes it to `MAIN_BOT_ID` (`"main"`). */
export const HOST_MAIN_BOT_ID = "goat";

export function matchesProactiveBotId(candidateBotId: string, expectedBotId: string): boolean {
  if (candidateBotId === expectedBotId) return true;
  const isMainCandidate = candidateBotId === MAIN_BOT_ID || candidateBotId === HOST_MAIN_BOT_ID;
  const isMainExpected = expectedBotId === MAIN_BOT_ID || expectedBotId === HOST_MAIN_BOT_ID;
  return isMainCandidate && isMainExpected;
}

export type ProactiveAction = Parameters<typeof buildProactiveActionFrame>[2];
export type ProactiveSourceKind = Extract<ProactiveAction, { readonly action: "mute_source" }>["kind"];
export type ProactiveStatusSnapshot = NonNullable<ReturnType<typeof extractProactiveStatusFromFrame>>;
export type ProactiveBriefing = NonNullable<ProactiveStatusSnapshot["latestBriefing"]>;
export type ProactiveBriefingItem = ProactiveBriefing["items"][number];
export type ProactiveAuditOutcome = NonNullable<ProactiveStatusSnapshot["lastOutcome"]>;
export type ProactiveLevel = typeof DEFAULT_PROACTIVE_BOT_SETTINGS.proactivityLevel;

export interface ProactiveBotSettings {
  readonly enabled: boolean;
  readonly proactivityLevel: ProactiveLevel;
  readonly morningBriefingEnabled: boolean;
  readonly morningBriefingTime: string;
  readonly morningBriefingWeekdays: Array<number>;
  readonly timezone?: string;
  readonly contextualNudgesEnabled: boolean;
  readonly paused: boolean;
  readonly pausedUntilMs?: number;
  readonly sources: {
    readonly threadsEnabled: boolean;
    readonly githubEnabled: boolean;
    readonly slackEnabled: boolean;
    readonly slackChannelIds: Array<string>;
    readonly discordEnabled: boolean;
    readonly discordChannelIds: Array<string>;
  };
  readonly mutedRepos: Array<string>;
  readonly mutedChannels: Array<string>;
  readonly mutedProjects: Array<string>;
  readonly dailyTokenBudget: number;
  readonly nudgeCooldownMinutes: number;
}

export interface ProactiveDraft {
  readonly id: string;
  readonly briefingId: string;
  readonly platform: "slack" | "discord";
  readonly connectionId: string;
  readonly channelId: string;
  readonly channelName: string;
  readonly threadTs?: string;
  readonly replyToMessageId?: string;
  readonly authorLabel: string;
  readonly sourceExcerpt: string;
  readonly draftText: string;
  readonly status: "pending" | "sending" | "enqueued" | "sent" | "ambiguous" | "failed" | "discarded";
  readonly externalMessageId?: string;
  readonly errorMessage?: string;
  readonly createdAtMs: number;
  readonly spentAtMs?: number;
}

export interface ProactiveDraftApprovalChallenge {
  readonly draftId: string;
  readonly approvalNonce: string;
  readonly expiresAtMs: number;
  readonly channelId: string;
  readonly threadTs?: string;
}

export interface ProactiveAuditEntry {
  readonly id: number;
  readonly botId: string;
  readonly runKind: "morning_briefing" | "contextual_nudge";
  readonly triggerKind: "schedule" | "event" | "manual";
  readonly outcome: ProactiveAuditOutcome;
  readonly tokenCostEst: number;
  readonly sources: Array<string>;
  readonly detail: string;
  readonly createdAtMs: number;
}

export interface ProactiveActionResult {
  readonly status?: ProactiveStatusSnapshot;
  readonly briefings?: Array<ProactiveBriefing>;
  readonly drafts?: Array<ProactiveDraft>;
  readonly draftChallenge?: ProactiveDraftApprovalChallenge;
  readonly draft?: ProactiveDraft;
  readonly audit?: Array<ProactiveAuditEntry>;
  readonly runOutcome?: ProactiveAuditOutcome;
  readonly message?: string;
}

type OutboundWireFrame =
  | ReturnType<typeof buildProactiveActionFrame>
  | {
      readonly type: "update_settings";
      readonly reqId: string;
      readonly clientRequestId: string;
      readonly proactiveBot: ProactiveBotSettings;
    };

interface InboundHostFrameLike {
  readonly subId?: unknown;
  readonly type: string;
  readonly environmentId?: unknown;
  readonly scopes?: unknown;
  readonly machine?: unknown;
  readonly settings?: { readonly proactiveBot?: ProactiveBotSettings };
  readonly reqId?: unknown;
  readonly ok?: boolean;
  readonly code?: string;
  readonly message?: string;
  readonly error?: { readonly code?: string; readonly message?: string };
  readonly value?: { readonly proactive?: ProactiveActionResult };
}

export interface ProactiveEnvState {
  readonly status: ProactiveStatusSnapshot | null;
  readonly settings: ProactiveBotSettings | null;
  readonly briefings: ReadonlyArray<ProactiveBriefing>;
  readonly draftsById: ReadonlyMap<string, ProactiveDraft>;
  readonly audit: ReadonlyArray<ProactiveAuditEntry>;
  readonly connected: boolean;
  readonly canWriteSettings: boolean;
  readonly canOperate: boolean;
}

const EMPTY_DRAFTS = new Map<string, ProactiveDraft>();
const EMPTY_PROACTIVE_STATE: ProactiveEnvState = {
  status: null,
  settings: null,
  briefings: [],
  draftsById: EMPTY_DRAFTS,
  audit: [],
  connected: false,
  canWriteSettings: false,
  canOperate: false,
};

export type ProactiveCommandResponse<T = ProactiveActionResult> =
  | { readonly ok: true; readonly data: T }
  | { readonly ok: false; readonly code: string; readonly message: string };

interface TrackedSocket {
  readonly pool: ReturnType<typeof mobilePoolObserver>;
  readonly socket: Socket.WebSocketLike;
  environmentId: string | null;
  readonly nodeId: string | null;
  ready: boolean;
  isMainSession: boolean;
  scopes: ReadonlyArray<string> | undefined;
}

interface PendingRequest {
  readonly socket: TrackedSocket;
  readonly kind: "proactive_action" | "update_settings";
  readonly timer: ReturnType<typeof setTimeout>;
  readonly resolve: (res: ProactiveCommandResponse<ProactiveActionResult>) => void;
}

interface MutableEnvStore {
  status: ProactiveStatusSnapshot | null;
  settings: ProactiveBotSettings | null;
  briefings: ReadonlyArray<ProactiveBriefing>;
  draftsById: Map<string, ProactiveDraft>;
  audit: ReadonlyArray<ProactiveAuditEntry>;
  snapshot: ProactiveEnvState;
}

const envStores = new Map<string, MutableEnvStore>();
const trackedSockets = new Set<TrackedSocket>();
const pendingRequests = new Map<string, PendingRequest>();
const listeners = new Set<() => void>();
const testOverrides = new Map<string, ProactiveEnvState>();

function notifyListeners(): void {
  for (const listener of [...listeners]) {
    listener();
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function socketsForEnv(environmentId: string): TrackedSocket[] {
  const out: TrackedSocket[] = [];
  for (const entry of trackedSockets) {
    if (entry.environmentId === environmentId && entry.ready && entry.socket.readyState === 1) {
      out.push(entry);
    }
  }
  return out;
}

function pickBestSocket(environmentId: string): TrackedSocket | null {
  const candidates = socketsForEnv(environmentId);
  if (candidates.length === 0) return null;
  const mainSockets = candidates.filter((entry) => entry.isMainSession);
  const pool = mainSockets.length > 0 ? mainSockets : candidates;
  return pool[pool.length - 1] ?? null;
}

function hasScope(scopes: ReadonlyArray<string> | undefined, required: string): boolean {
  return scopes === undefined || scopes.includes(required);
}

function buildSnapshot(environmentId: string, store: MutableEnvStore): ProactiveEnvState {
  const active = pickBestSocket(environmentId);
  const connected = active !== null;
  const scopes = active?.scopes;
  return {
    status: store.status,
    settings: store.settings,
    briefings: store.briefings,
    draftsById: new Map(store.draftsById),
    audit: store.audit,
    connected,
    canWriteSettings: connected && hasScope(scopes, "settings:write"),
    canOperate: connected && hasScope(scopes, "orchestration:operate"),
  };
}

function getOrCreateStore(environmentId: string): MutableEnvStore {
  let store = envStores.get(environmentId);
  if (store === undefined) {
    store = {
      status: null,
      settings: null,
      briefings: [],
      draftsById: new Map(),
      audit: [],
      snapshot: EMPTY_PROACTIVE_STATE,
    };
    store.snapshot = buildSnapshot(environmentId, store);
    envStores.set(environmentId, store);
  }
  return store;
}

function refreshEnvSnapshot(environmentId: string): void {
  const store = getOrCreateStore(environmentId);
  store.snapshot = buildSnapshot(environmentId, store);
  notifyListeners();
}

function applyProactiveResult(environmentId: string, result: ProactiveActionResult): void {
  const store = getOrCreateStore(environmentId);
  if (result.status !== undefined) {
    store.status = result.status;
  }
  if (result.briefings !== undefined) {
    store.briefings = result.briefings;
  }
  if (result.drafts !== undefined) {
    for (const draft of result.drafts) {
      store.draftsById.set(draft.id, draft);
    }
  }
  if (result.draft !== undefined) {
    store.draftsById.set(result.draft.id, result.draft);
  }
  if (result.audit !== undefined) {
    store.audit = result.audit;
  }
  refreshEnvSnapshot(environmentId);
}

function handleInboundFrame(tracked: TrackedSocket, raw: unknown): void {
  if (typeof raw !== "string") return;
  let frame: InboundHostFrameLike;
  try {
    frame = JSON.parse(raw) as InboundHostFrameLike;
  } catch {
    return;
  }
  if (typeof frame !== "object" || frame === null || typeof frame.type !== "string") return;

  if (frame.type === "host_status") tracked.pool.status(frame as HostStatus);
  if (frame.type === "error") tracked.pool.failure(frame.subId);
  if (frame.type === "phone_hello") {
    tracked.pool.hello(frame.environmentId);
    if (typeof frame.environmentId === "string" && frame.environmentId.length > 0) {
      tracked.environmentId = frame.environmentId;
    }
    tracked.scopes = Array.isArray(frame.scopes)
      ? frame.scopes.filter((s): s is string => typeof s === "string")
      : undefined;
    tracked.ready = true;
    if (tracked.environmentId) {
      refreshEnvSnapshot(tracked.environmentId);
    }
    return;
  }

  const envId = tracked.environmentId;
  if (!envId) return;

  if (frame.type === "settings") {
    tracked.isMainSession = true;
    if (frame.machine === undefined) {
      const store = getOrCreateStore(envId);
      store.settings = frame.settings?.proactiveBot ?? DEFAULT_PROACTIVE_BOT_SETTINGS;
      refreshEnvSnapshot(envId);
    }
    return;
  }

  if (frame.type === "cards_caught_up") {
    tracked.isMainSession = true;
    refreshEnvSnapshot(envId);
    return;
  }

  const proactiveStatus = extractProactiveStatusFromFrame(
    frame as Parameters<typeof extractProactiveStatusFromFrame>[0],
  );
  if (proactiveStatus !== null) {
    tracked.isMainSession = true;
    const store = getOrCreateStore(envId);
    store.status = proactiveStatus;
    refreshEnvSnapshot(envId);
    return;
  }

  if (frame.type === "command_result" || frame.type === "error") {
    const reqId = frame.reqId;
    if (typeof reqId !== "string") return;
    const pending = pendingRequests.get(reqId);
    if (!pending) return;
    pendingRequests.delete(reqId);
    clearTimeout(pending.timer);
    if (frame.type === "error") {
      pending.resolve({
        ok: false,
        code: frame.code ?? "error",
        message: frame.message ?? "Request failed.",
      });
      return;
    }
    if (!frame.ok) {
      pending.resolve({
        ok: false,
        code: frame.error?.code ?? "command_failed",
        message: frame.error?.message ?? "Command failed.",
      });
      return;
    }
    const result = frame.value?.proactive ?? {};
    if (pending.kind === "proactive_action" && frame.value?.proactive !== undefined) {
      applyProactiveResult(envId, frame.value.proactive);
    }
    pending.resolve({ ok: true, data: result });
  }
}

/**
 * Attaches proactive frame observation & command dispatch to an open `PenSocket` (or any
 * `Socket.WebSocketLike`) without creating an extra connection.
 */
export function attachMobileProactiveSocket(
  socket: Socket.WebSocketLike,
  environmentId?: string | null,
  nodeId?: string | null,
): () => void {
  const tracked: TrackedSocket = {
    pool: mobilePoolObserver(environmentId),
    socket,
    environmentId: environmentId && environmentId.length > 0 ? environmentId : null,
    nodeId: nodeId && nodeId.length > 0 ? nodeId : null,
    ready: false,
    isMainSession: false,
    scopes: undefined,
  };
  trackedSockets.add(tracked);

  const onMessage = (event: Socket.WebSocketEvent) => {
    if ("data" in event) {
      handleInboundFrame(tracked, event.data);
    }
  };
  const onClose = () => {
    tracked.pool.close();
    tracked.ready = false;
    trackedSockets.delete(tracked);
    for (const [reqId, pending] of pendingRequests) {
      if (pending.socket === tracked) {
        pendingRequests.delete(reqId);
        clearTimeout(pending.timer);
        pending.resolve({
          ok: false,
          code: "connection_closed",
          message: "Connection closed before the computer answered.",
        });
      }
    }
    if (tracked.environmentId) {
      refreshEnvSnapshot(tracked.environmentId);
    }
  };

  socket.addEventListener("message", onMessage);
  socket.addEventListener("close", onClose);
  return () => {
    socket.removeEventListener("message", onMessage);
    socket.removeEventListener("close", onClose);
    onClose();
  };
}

export function hasActiveProactiveSocket(environmentId: EnvironmentId | null): boolean {
  if (environmentId === null) return false;
  return pickBestSocket(environmentId) !== null;
}

export function getProactiveEnvState(environmentId: EnvironmentId | null): ProactiveEnvState {
  if (environmentId === null) return EMPTY_PROACTIVE_STATE;
  const override = testOverrides.get(environmentId);
  if (override !== undefined) return override;
  return envStores.get(environmentId)?.snapshot ?? EMPTY_PROACTIVE_STATE;
}

export function useMobileProactiveState(environmentId: EnvironmentId | null): ProactiveEnvState {
  return useSyncExternalStore(
    subscribe,
    () => getProactiveEnvState(environmentId),
    () => EMPTY_PROACTIVE_STATE,
  );
}

function sendSocketCommand(
  environmentId: EnvironmentId,
  kind: PendingRequest["kind"],
  buildFrame: (reqId: string, clientRequestId: string) => OutboundWireFrame,
  timeoutMs = 15_000,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  const tracked = pickBestSocket(environmentId);
  if (!tracked) {
    return Promise.resolve({
      ok: false,
      code: "not_connected",
      message: "Computer is not connected.",
    });
  }
  const reqId = uuidv4();
  const clientRequestId = uuidv4();
  const frame = buildFrame(reqId, clientRequestId);
  let serialized: string;
  try {
    serialized = JSON.stringify(frame);
  } catch {
    return Promise.resolve({
      ok: false,
      code: "serialize_failed",
      message: "Could not encode command frame.",
    });
  }

  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      pendingRequests.delete(reqId);
      resolve({
        ok: false,
        code: "timeout",
        message: "The computer did not answer in time.",
      });
    }, timeoutMs);

    pendingRequests.set(reqId, {
      socket: tracked,
      kind,
      timer,
      resolve,
    });

    try {
      tracked.socket.send(serialized);
    } catch {
      pendingRequests.delete(reqId);
      clearTimeout(timer);
      resolve({
        ok: false,
        code: "send_failed",
        message: "Could not send command to the computer.",
      });
    }
  });
}

export function runProactiveAction(
  environmentId: EnvironmentId,
  action: ProactiveAction,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  const timeoutMs =
    action.action === "run_now" || action.action === "send_draft" ? 30_000 : 15_000;
  return sendSocketCommand(
    environmentId,
    "proactive_action",
    (reqId, clientRequestId) => buildProactiveActionFrame(reqId, clientRequestId, action),
    timeoutMs,
  );
}

export async function updateProactiveBotSettings(
  environmentId: EnvironmentId,
  proactiveBot: ProactiveBotSettings,
): Promise<ProactiveCommandResponse<ProactiveBotSettings>> {
  const response = await sendSocketCommand(
    environmentId,
    "update_settings",
    (reqId, clientRequestId) => ({
      type: "update_settings",
      reqId,
      clientRequestId,
      proactiveBot,
    }),
  );
  if (!response.ok) {
    return response;
  }
  const store = getOrCreateStore(environmentId);
  store.settings = proactiveBot;
  refreshEnvSnapshot(environmentId);
  return { ok: true, data: proactiveBot };
}

export function refreshProactiveBriefings(
  environmentId: EnvironmentId,
  limit = 10,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "list_briefings", limit });
}

export function refreshProactiveAudit(
  environmentId: EnvironmentId,
  limit = 10,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "list_audit", limit });
}

export function runProactiveNow(
  environmentId: EnvironmentId,
  forceIncludeRecent = false,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "run_now", forceIncludeRecent });
}

export function dismissProactiveBriefing(
  environmentId: EnvironmentId,
  briefingId: string,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "dismiss_briefing", briefingId });
}

export function markProactiveBriefingRead(
  environmentId: EnvironmentId,
  briefingId: string,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "mark_briefing_read", briefingId });
}

export function snoozeProactiveItem(
  environmentId: EnvironmentId,
  causeKey: string,
  untilMs: number,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "snooze_item", causeKey, untilMs });
}

export function muteProactiveSource(
  environmentId: EnvironmentId,
  kind: ProactiveSourceKind,
  sourceId: string,
  muted: boolean,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "mute_source", kind, sourceId, muted });
}

export function prepareProactiveDraftSend(
  environmentId: EnvironmentId,
  draftId: string,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "prepare_draft_send", draftId });
}

export function sendProactiveDraftConfirmed(
  environmentId: EnvironmentId,
  input: {
    readonly draftId: string;
    readonly approvalNonce: string;
    readonly expectedChannelId: string;
    readonly expectedThreadTs?: string | undefined;
    readonly text: string;
  },
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  const approvedTextSha256 = sha256HexUtf8(input.text);
  return runProactiveAction(environmentId, {
    action: "send_draft",
    draftId: input.draftId,
    approvalNonce: input.approvalNonce,
    expectedChannelId: input.expectedChannelId,
    ...(input.expectedThreadTs !== undefined
      ? { expectedThreadTs: input.expectedThreadTs }
      : {}),
    text: input.text,
    approvedTextSha256,
  });
}

export function discardProactiveDraft(
  environmentId: EnvironmentId,
  draftId: string,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(environmentId, { action: "discard_draft", draftId });
}

export function updateDiscordPassiveToken(
  environmentId: EnvironmentId,
  token?: string,
): Promise<ProactiveCommandResponse<ProactiveActionResult>> {
  return runProactiveAction(
    environmentId,
    token !== undefined ? { action: "update_discord_token", token } : { action: "update_discord_token" },
  );
}

/** Test-only helper: sets an override snapshot for `environmentId`. */
export function setProactiveStateForTests(
  environmentId: EnvironmentId,
  state: ProactiveEnvState | null,
): void {
  if (state === null) {
    testOverrides.delete(environmentId);
  } else {
    testOverrides.set(environmentId, state);
  }
  notifyListeners();
}

/** Test-only helper: clears all tracked proactive stores, sockets, and pending requests. */
export function resetProactiveClientForTests(): void {
  testOverrides.clear();
  envStores.clear();
  for (const pending of pendingRequests.values()) {
    clearTimeout(pending.timer);
  }
  pendingRequests.clear();
  trackedSockets.clear();
  notifyListeners();
}
