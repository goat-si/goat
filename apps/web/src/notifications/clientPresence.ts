import { visibleInterval } from "../lib/visibleInterval.ts";
// Pure TS client surface presence emitter: sends ClientFrame::SetClientPresence on focus,
// visibility, UI mode/thread/inbox selection, voice capture, reconnect, and a 25s heartbeat while
// focused so the host PresenceRegistry knows when desktop is active (0 React hooks).
import type { ClientFrame } from "@goat2/contracts-rs";
import type { FrameOf } from "@goat2/client";
import type { HostState } from "../host/store.ts";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { activeInboxThreadId, subscribeActiveInboxThread } from "../inbox/inboxSelection.ts";
import { isVoiceActive, subscribeVoiceActivity } from "../voice/voiceCapture.ts";

export type ClientPresencePayload = Omit<FrameOf<ClientFrame, "set_client_presence">, "type" | "seq">;

export interface PresenceClient {
  setClientPresence(input: ClientPresencePayload): void;
  subscribeConnection(listener: () => void): () => void;
  getSnapshot(): { readonly state: Pick<HostState, "cards" | "bots" | "cardsCaughtUp"> };
}

export interface ClientPresenceDeps {
  readonly client: PresenceClient;
  readonly ui: UiStore;
  readonly openThreadIds: (ui: UiState, state: Pick<HostState, "cards" | "bots" | "cardsCaughtUp">) => string[];
  readonly isDesktop: () => boolean;
  readonly bannersDeliverable: () => boolean;
  readonly heartbeatMs?: number;
  readonly subscribeRoster?: (changed: () => void) => () => void;
}

const DEFAULT_HEARTBEAT_MS = 25_000;

export function startClientPresence(deps: ClientPresenceDeps): () => void {
  const heartbeatMs = deps.heartbeatMs ?? DEFAULT_HEARTBEAT_MS;
  let stopped = false;
  let lastKey = "";

  const buildPayload = (): ClientPresencePayload => {
    const uiState = deps.ui.get();
    const visible = typeof document === "undefined" ? true : document.visibilityState === "visible";
    const focused = typeof document === "undefined" ? true : visible && document.hasFocus();
    const activeThreadIds = deps.openThreadIds(uiState, deps.client.getSnapshot().state);
    const selectedInbox = uiState.mode === "inbox" ? activeInboxThreadId() : null;
    return {
      deviceKind: deps.isDesktop() ? "desktop" : "web",
      focused,
      visible,
      mode: uiState.mode,
      ...(activeThreadIds.length > 0 ? { activeThreadIds } : {}),
      ...(selectedInbox ? { selectedInboxRequestId: selectedInbox } : {}),
      voiceActive: isVoiceActive(),
      bannersDeliverable: deps.bannersDeliverable(),
    };
  };

  const emit = (force: boolean) => {
    if (stopped) return;
    const payload = buildPayload();
    const key = JSON.stringify(payload);
    if (!force && key === lastKey) return;
    lastKey = key;
    deps.client.setClientPresence(payload);
  };

  const onFocusOrVis = () => emit(false);
  if (typeof window !== "undefined") {
    window.addEventListener("focus", onFocusOrVis);
    window.addEventListener("blur", onFocusOrVis);
  }
  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", onFocusOrVis);
  }
  const stopRoster = deps.subscribeRoster?.(() => emit(false));
  const stopUi = deps.ui.subscribe(() => emit(false));
  const stopInbox = subscribeActiveInboxThread(() => emit(false));
  const stopVoice = subscribeVoiceActivity(() => emit(false));
  const stopConn = deps.client.subscribeConnection(() => emit(true));

  const stopHeartbeat = visibleInterval(() => {
    const payload = buildPayload();
    if (payload.focused && payload.visible) {
      lastKey = JSON.stringify(payload);
      deps.client.setClientPresence(payload);
    }
  }, heartbeatMs, { onShow: () => {} });

  emit(true);

  return () => {
    stopped = true;
    stopHeartbeat();
    if (typeof window !== "undefined") {
      window.removeEventListener("focus", onFocusOrVis);
      window.removeEventListener("blur", onFocusOrVis);
    }
    if (typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", onFocusOrVis);
    }
    stopRoster?.();
    stopUi();
    stopInbox();
    stopVoice();
    stopConn();
  };
}
