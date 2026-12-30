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
      setClientPresence: (payload: ClientPresencePayload) => sent.push(payload),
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
      deviceKind: "desktop", focused: true, visible: true, mode: "threads",
      activeThreadIds: ["thr-1"], voiceActive: false, bannersDeliverable: true,
    });

    ui.set({ threadId: "thr-1" });
    expect(sent).toHaveLength(1);

    ui.set({ mode: "inbox", threadId: null });
    setActiveInboxThreadId("thr-inbox");
    expect(sent.at(-1)).toMatchObject({ mode: "inbox", selectedInboxRequestId: "thr-inbox" });

    const beforeBeat = sent.length;
    vi.advanceTimersByTime(25_000);
    expect(sent.length).toBe(beforeBeat + 1);

    const beforeReconnect = sent.length;
    for (const listener of connListeners) listener();
    expect(sent.length).toBe(beforeReconnect + 1);

    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    window.dispatchEvent(new Event("blur"));
    expect(sent.at(-1)?.focused).toBe(false);
    const afterBlur = sent.length;
    vi.advanceTimersByTime(50_000);
    expect(sent.length).toBe(afterBlur);

    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(vi.getTimerCount()).toBe(0);
    expect(sent.at(-1)?.visible).toBe(false);
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(sent.at(-1)?.visible).toBe(true);
    const afterShow = sent.length;
    stop();
    setActiveInboxThreadId("thr-after-stop");
    expect(sent.length).toBe(afterShow);
  });
});
