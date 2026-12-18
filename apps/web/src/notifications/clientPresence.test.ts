// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { setActiveInboxThreadId } from "../inbox/inboxSelection.ts";
import { DEFAULT_UI, UiStore } from "../ui-state/uiState.ts";
import { startClientPresence, type ClientPresencePayload } from "./clientPresence.ts";

describe("startClientPresence", () => {
  afterEach(() => {
    setActiveInboxThreadId(null);
    vi.useRealTimers();
  });

  it("emits initial presence, dedupes identical payloads, tracks inbox/voice/focus/visibility/reconnect, and cleans up", () => {
    vi.useFakeTimers();
    const sent: ClientPresencePayload[] = [];
    const connListeners = new Set<() => void>();
    const ui = new UiStore({ ...DEFAULT_UI, mode: "threads", threadId: "thr-1" }, null);
    const client = {
      setClientPresence: (payload: ClientPresencePayload) => {
        sent.push(payload);
      },
      subscribeConnection: (listener: () => void) => {
        connListeners.add(listener);
        return () => connListeners.delete(listener);
      },
      getSnapshot: () => ({ state: { cards: {}, bots: {}, cardsCaughtUp: true } }),
    };

    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });

    const stop = startClientPresence({
      client,
      ui,
      openThreadIds: (state) => (state.threadId ? [state.threadId] : []),
      isDesktop: () => true,
      bannersDeliverable: () => true,
      heartbeatMs: 25_000,
    });

    expect(sent).toHaveLength(1);
    expect(sent[0]).toEqual({
      deviceKind: "desktop",
      focused: true,
      visible: true,
      mode: "threads",
      activeThreadIds: ["thr-1"],
      voiceActive: false,
      bannersDeliverable: true,
    });

    // Identical UI emit does not re-send.
    ui.set({ threadId: "thr-1" });
    expect(sent).toHaveLength(1);

    // Switching to inbox and selecting a thread updates mode + selectedInboxRequestId.
    ui.set({ mode: "inbox", threadId: null });
    setActiveInboxThreadId("thr-inbox");
    expect(sent.at(-1)).toMatchObject({ mode: "inbox", selectedInboxRequestId: "thr-inbox" });

    // Heartbeat forces re-emit while focused+visible.
    const beforeBeat = sent.length;
    vi.advanceTimersByTime(25_000);
    expect(sent.length).toBe(beforeBeat + 1);

    // Reconnect forces re-emit even with identical payload.
    const beforeReconnect = sent.length;
    for (const listener of connListeners) listener();
    expect(sent.length).toBe(beforeReconnect + 1);

    // Window blur updates focused=false and stops heartbeat emissions.
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    window.dispatchEvent(new Event("blur"));
    expect(sent.at(-1)?.focused).toBe(false);
    const afterBlur = sent.length;
    vi.advanceTimersByTime(50_000);
    expect(sent.length).toBe(afterBlur);

    // Stop unsubscribes all listeners.
    stop();
    setActiveInboxThreadId("thr-after-stop");
    expect(sent.length).toBe(afterBlur);
  });
});
