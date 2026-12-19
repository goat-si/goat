// In-memory sidecar slots for the demo host. The bearer token is kept only in a side map and is never
// copied onto a SidecarSlotView, an error message, or a command result.
import type {
  BotChannelOp,
  BotChannelResult,
  SidecarSlotInput,
  SidecarSlotSettings,
  SidecarSlotSummary,
  SidecarSlotView,
} from "@goat2/contracts-rs";
import { SIDECAR_SLOT_ID_RE, isLoopbackSidecarBaseUrl } from "../../settings/sidecarSlotRules.ts";

type SidecarOp = Extract<
  BotChannelOp,
  {
    op:
      | "list_sidecar_slots"
      | "upsert_sidecar_slot"
      | "reconnect_sidecar_slot"
      | "stop_and_restart_sidecar_slot"
      | "remove_sidecar_slot";
  }
>;

interface SidecarStore {
  slots: SidecarSlotView[];
  tokens: Map<string, string>;
}

const stores = new WeakMap<object, SidecarStore>();

function seedView(): SidecarSlotView {
  const settings: SidecarSlotSettings = {
    slotId: "local-bot",
    displayName: "Local bot",
    baseUrl: "http://127.0.0.1:8787",
    enabled: true,
    effectiveRuntimeMode: "approval-required",
    allowedSenderIds: ["owner"],
    openDm: false,
    allowAttachments: false,
    backpressurePolicy: "drop_newest",
    hasBearerToken: true,
    eventsPath: "/events",
    healthPath: "/health",
    outboundPath: "/outbound",
    shutdownPath: "/shutdown",
  };
  const summary: SidecarSlotSummary = {
    id: "local-bot",
    displayName: "Local bot",
    baseUrl: "http://127.0.0.1:8787",
    state: "healthy",
    healthy: true,
    backpressurePolicy: "drop_newest",
    consecutiveFailures: 0,
    reconnectCount: 0,
    eventsReceived: 3,
    eventsDropped: 0,
  };
  return {
    settings,
    summary,
    pendingInbound: 0,
    lastReceipt: { requestId: "req_demo", state: "upstream_confirmed", updatedAtMs: 0 },
  };
}

function storeFor(host: object): SidecarStore {
  let store = stores.get(host);
  if (!store) {
    store = { slots: [seedView()], tokens: new Map([["local-bot", "stored"]]) };
    stores.set(host, store);
  }
  return store;
}

function cloneSlot(slot: SidecarSlotView): SidecarSlotView {
  return {
    settings: { ...slot.settings, allowedSenderIds: [...slot.settings.allowedSenderIds] },
    pendingInbound: slot.pendingInbound,
    ...(slot.summary ? { summary: { ...slot.summary } } : {}),
    ...(slot.lastReceipt ? { lastReceipt: { ...slot.lastReceipt } } : {}),
  };
}

function findSlot(store: SidecarStore, slotId: string): SidecarSlotView | undefined {
  return store.slots.find((slot) => slot.settings.slotId === slotId);
}

function writeSlot(store: SidecarStore, slot: SidecarSlotView): void {
  const idx = store.slots.findIndex((item) => item.settings.slotId === slot.settings.slotId);
  if (idx >= 0) store.slots[idx] = slot;
  else store.slots.push(slot);
}

function freshSummary(settings: SidecarSlotSettings, state: SidecarSlotSummary["state"]): SidecarSlotSummary {
  return {
    id: settings.slotId,
    displayName: settings.displayName,
    baseUrl: settings.baseUrl,
    state,
    healthy: state === "healthy",
    backpressurePolicy: settings.backpressurePolicy,
    consecutiveFailures: 0,
    reconnectCount: 0,
    eventsReceived: 0,
    eventsDropped: 0,
  };
}

function applyUpsert(store: SidecarStore, input: SidecarSlotInput): SidecarSlotView {
  if (!SIDECAR_SLOT_ID_RE.test(input.slotId)) throw new Error("Slot id is invalid.");
  if (!isLoopbackSidecarBaseUrl(input.baseUrl)) throw new Error("Base URL must be a loopback http origin.");
  const prev = findSlot(store, input.slotId);
  const token = input.bearerToken?.trim() ?? "";
  if (!prev && token.length === 0) throw new Error("A bearer token is required for a new sidecar slot.");
  if (token.length > 0) store.tokens.set(input.slotId, token);
  const eventsPath = input.eventsPath ?? prev?.settings.eventsPath;
  const healthPath = input.healthPath ?? prev?.settings.healthPath;
  const outboundPath = input.outboundPath ?? prev?.settings.outboundPath;
  const shutdownPath = input.shutdownPath ?? prev?.settings.shutdownPath;
  const targetBotId = input.targetBotId ?? prev?.settings.targetBotId;
  const settings: SidecarSlotSettings = {
    slotId: input.slotId,
    displayName: input.displayName,
    baseUrl: input.baseUrl,
    enabled: input.enabled,
    effectiveRuntimeMode: input.effectiveRuntimeMode ?? prev?.settings.effectiveRuntimeMode ?? "approval-required",
    allowedSenderIds: input.allowedSenderIds ? [...input.allowedSenderIds] : [...(prev?.settings.allowedSenderIds ?? [])],
    openDm: input.openDm ?? prev?.settings.openDm ?? false,
    allowAttachments: input.allowAttachments ?? prev?.settings.allowAttachments ?? false,
    backpressurePolicy: input.backpressurePolicy ?? prev?.settings.backpressurePolicy ?? "drop_newest",
    hasBearerToken: store.tokens.has(input.slotId),
    ...(targetBotId ? { targetBotId } : {}),
    ...(eventsPath ? { eventsPath } : {}),
    ...(healthPath ? { healthPath } : {}),
    ...(outboundPath ? { outboundPath } : {}),
    ...(shutdownPath ? { shutdownPath } : {}),
  };
  let summary: SidecarSlotSummary | undefined;
  if (!settings.enabled) {
    summary = prev?.summary
      ? { ...prev.summary, id: settings.slotId, displayName: settings.displayName, baseUrl: settings.baseUrl, state: "stopped", healthy: false }
      : undefined;
  } else if (prev?.summary) {
    summary = { ...prev.summary, id: settings.slotId, displayName: settings.displayName, baseUrl: settings.baseUrl };
  } else {
    summary = freshSummary(settings, "healthy");
  }
  const next: SidecarSlotView = {
    settings,
    pendingInbound: prev?.pendingInbound ?? 0,
    ...(summary ? { summary } : {}),
    ...(prev?.lastReceipt ? { lastReceipt: { ...prev.lastReceipt } } : {}),
  };
  writeSlot(store, next);
  return cloneSlot(next);
}

function reconnectSlot(store: SidecarStore, slotId: string): SidecarSlotView {
  const prev = findSlot(store, slotId);
  if (!prev) throw new Error("Sidecar slot not found.");
  const state = prev.settings.enabled ? "healthy" : "stopped";
  const summary: SidecarSlotSummary = prev.summary
    ? {
        ...prev.summary,
        state,
        healthy: state === "healthy",
        reconnectCount: prev.summary.reconnectCount + 1,
        consecutiveFailures: 0,
      }
    : { ...freshSummary(prev.settings, state), reconnectCount: 1 };
  const next: SidecarSlotView = { ...cloneSlot(prev), summary };
  writeSlot(store, next);
  return cloneSlot(next);
}

export function runFakeSidecarSlotOp(host: object, request: SidecarOp): BotChannelResult {
  const store = storeFor(host);
  switch (request.op) {
    case "list_sidecar_slots":
      return { kind: "sidecar_slots", slots: store.slots.map(cloneSlot) };
    case "upsert_sidecar_slot":
      return { kind: "sidecar_slot", slot: applyUpsert(store, request.slot) };
    case "reconnect_sidecar_slot":
    case "stop_and_restart_sidecar_slot":
      return { kind: "sidecar_slot", slot: reconnectSlot(store, request.slotId) };
    case "remove_sidecar_slot": {
      if (!findSlot(store, request.slotId)) throw new Error("Sidecar slot not found.");
      store.slots = store.slots.filter((slot) => slot.settings.slotId !== request.slotId);
      store.tokens.delete(request.slotId);
      return { kind: "removed", connectionId: request.slotId };
    }
  }
}
