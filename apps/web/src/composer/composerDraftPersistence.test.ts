// @vitest-environment jsdom
// P14-6 pillar 1: no synchronous localStorage write on the typing path. Typing waits for the quiet window and then an
// idle callback; a discrete change waits only for the idle callback; pagehide and visibilitychange(hidden) still write
// synchronously; without requestIdleCallback a timer bounds the wait.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __resetComposerDraftStoreForTests,
  addComposerLargePaste,
  clearComposerDraft,
  COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS,
  COMPOSER_DRAFTS_STORAGE_KEY,
  getComposerDraft,
  setComposerDraftText,
} from "./composerDraftStore.ts";
import { createLargePasteChip } from "./largePaste.ts";

type IdleCallback = (deadline: IdleDeadline) => void;
let idleQueue: IdleCallback[] = [];

function installIdleCallbacks(): void {
  idleQueue = [];
  vi.stubGlobal("requestIdleCallback", (run: IdleCallback) => idleQueue.push(run));
  vi.stubGlobal("cancelIdleCallback", (handle: number) => {
    idleQueue[handle - 1] = () => {};
  });
}

function runIdleCallbacks(): void {
  const queued = idleQueue;
  idleQueue = [];
  for (const run of queued) run({ didTimeout: false, timeRemaining: () => 50 });
}

function storedDrafts(): Record<string, { text?: string }> {
  const raw = window.localStorage.getItem(COMPOSER_DRAFTS_STORAGE_KEY);
  return raw === null ? {} : (JSON.parse(raw) as { byKey: Record<string, { text?: string }> }).byKey;
}

beforeEach(() => {
  vi.useFakeTimers();
  window.localStorage.clear();
  __resetComposerDraftStoreForTests({ clearStorage: true });
});

afterEach(() => {
  __resetComposerDraftStoreForTests({ clearStorage: true });
  // Restore the spies (they wrap the fake timers) before the real timers come back.
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("composer draft persistence off the typing path", () => {
  it("types 60 keystrokes with no storage write and one quiet-window timer, then writes once in an idle callback", () => {
    installIdleCallbacks();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const setTimer = vi.spyOn(globalThis, "setTimeout");
    const clearTimer = vi.spyOn(globalThis, "clearTimeout");
    let text = "";
    for (let i = 0; i < 60; i += 1) {
      text += "a";
      setComposerDraftText("t-typing", text);
      vi.advanceTimersByTime(40);
    }
    expect(setItem).not.toHaveBeenCalled();
    // One timer per quiet window (re-armed from the last edit when it fires), never cleared and set per keystroke.
    expect(setTimer.mock.calls.length).toBeLessThanOrEqual(Math.ceil((60 * 40) / COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS) + 1);
    expect(clearTimer).not.toHaveBeenCalled();

    vi.advanceTimersByTime(COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS);
    // The quiet window ended: the write waits for the browser's idle period, never runs in the timer task.
    expect(setItem).not.toHaveBeenCalled();
    expect(idleQueue).toHaveLength(1);

    runIdleCallbacks();
    expect(setItem).toHaveBeenCalledTimes(1);
    expect(storedDrafts()["t-typing"]?.text).toBe("a".repeat(60));
  });

  it("never writes synchronously for a discrete change (a large paste chip, a clear): it asks for the next idle period", () => {
    installIdleCallbacks();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const removeItem = vi.spyOn(Storage.prototype, "removeItem");
    addComposerLargePaste("t-paste", createLargePasteChip("x".repeat(64 * 1024), { id: "p-64k" }));
    expect(setItem).not.toHaveBeenCalled();
    runIdleCallbacks();
    expect(setItem).toHaveBeenCalledTimes(1);

    clearComposerDraft("t-paste");
    expect(removeItem).not.toHaveBeenCalled();
    runIdleCallbacks();
    expect(removeItem).toHaveBeenCalledTimes(1);
    expect(storedDrafts()["t-paste"]).toBeUndefined();
  });

  it("writes synchronously on pagehide and visibilitychange(hidden), so closing the tab keeps the last keystroke", () => {
    installIdleCallbacks();
    setComposerDraftText("t-close", "typed right before closing");
    expect(storedDrafts()["t-close"]).toBeUndefined();
    window.dispatchEvent(new Event("pagehide"));
    expect(storedDrafts()["t-close"]?.text).toBe("typed right before closing");

    setComposerDraftText("t-close", "typed before switching tabs");
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    try {
      document.dispatchEvent(new Event("visibilitychange"));
    } finally {
      Reflect.deleteProperty(document, "visibilityState");
    }
    expect(storedDrafts()["t-close"]?.text).toBe("typed before switching tabs");

    // A reload reads what the lifecycle write left.
    __resetComposerDraftStoreForTests();
    expect(getComposerDraft("t-close").text).toBe("typed before switching tabs");
  });

  it("bounds the wait with a timer where the browser has no requestIdleCallback", () => {
    vi.stubGlobal("requestIdleCallback", undefined);
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    setComposerDraftText("t-safari", "no idle callbacks here");
    vi.advanceTimersByTime(COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS - 1);
    expect(setItem).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(setItem).toHaveBeenCalledTimes(1);

    addComposerLargePaste("t-safari", createLargePasteChip("y".repeat(8 * 1024), { id: "p-8k" }));
    expect(setItem).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(0);
    expect(setItem).toHaveBeenCalledTimes(2);
  });
});
