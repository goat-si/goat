// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { createReadAloudManager, type ReadAloudUtterance } from "./readAloudManager.ts";

class FakeUtterance implements ReadAloudUtterance {
  text: string;
  lang = "";
  voice: SpeechSynthesisVoice | null = null;
  rate = 1;
  onstart: (() => void) | null = null;
  onend: (() => void) | null = null;
  onerror: ((event: { readonly error?: string }) => void) | null = null;
  constructor(text: string) {
    this.text = text;
  }
}

function createFakeSynth(voices: SpeechSynthesisVoice[] = []) {
  const spoken: FakeUtterance[] = [];
  const cancel = vi.fn(() => {
    const current = spoken.at(-1);
    current?.onerror?.({ error: "canceled" });
  });
  const speak = vi.fn((utterance: ReadAloudUtterance) => {
    spoken.push(utterance as FakeUtterance);
    utterance.onstart?.();
  });
  const getVoices = vi.fn(() => voices);
  return { synth: { speak, cancel, getVoices }, spoken, cancel, speak, getVoices };
}

describe("createReadAloudManager", () => {
  it("reports unavailable cleanly when speechSynthesis is absent", () => {
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => null,
      createUtterance: null,
    });
    expect(manager.isSupported()).toBe(false);
    expect(manager.speak("m1", "Hello", { locale: "en", scopeKey: "t1" })).toBe("unavailable");
    expect(manager.getSnapshot()).toEqual({ activeId: null, status: "idle", errorId: null });
  });

  it("enforces single active utterance, chains chunks, and ignores stale callbacks", () => {
    const koVoice = { name: "Yuna", lang: "ko-KR", localService: true, default: true, voiceURI: "yuna" } as SpeechSynthesisVoice;
    const { synth, spoken, cancel } = createFakeSynth([koVoice]);
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => synth,
      createUtterance: (text) => new FakeUtterance(text),
    });

    const longText = "First sentence here. ".repeat(15).trim();
    expect(manager.speak("m1", longText, { locale: "en", scopeKey: "t1" })).toBe("started");
    expect(manager.getSnapshot().activeId).toBe("m1");
    expect(manager.getSnapshot().status).toBe("speaking");
    const firstChunk = spoken[0]!;
    expect(firstChunk.lang).toBe("en-US");

    // Advance chunk 1 -> chunk 2
    firstChunk.onend?.();
    expect(spoken.length).toBeGreaterThanOrEqual(2);
    expect(manager.getSnapshot().activeId).toBe("m1");

    // Starting m2 cleanly cancels m1 and ignores stale m1 callbacks
    expect(manager.speak("m2", "안녕하세요 반갑습니다", { locale: "en", scopeKey: "t1" })).toBe("started");
    expect(cancel).toHaveBeenCalled();
    expect(manager.getSnapshot().activeId).toBe("m2");
    const m2Utterance = spoken.at(-1)!;
    expect(m2Utterance.lang).toBe("ko-KR");
    expect(m2Utterance.voice).toBe(koVoice);

    // Stale callback from firstChunk must NOT stop m2
    firstChunk.onend?.();
    expect(manager.getSnapshot().activeId).toBe("m2");

    // Completing m2 returns to idle
    m2Utterance.onend?.();
    expect(manager.getSnapshot()).toEqual({ activeId: null, status: "idle", errorId: null });
  });

  it("stops on Escape via Tier 4 Escape stack (allows open tooltip, respects dialog, consumes event)", () => {
    const { synth, cancel } = createFakeSynth();
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => synth,
      createUtterance: (text) => new FakeUtterance(text),
    });

    manager.speak("m1", "Read this aloud", { locale: "en", scopeKey: "t1" });
    expect(manager.getSnapshot().activeId).toBe("m1");

    // Open dialog blocks Escape from stopping TTS
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.append(dialog);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    expect(manager.getSnapshot().activeId).toBe("m1");
    dialog.remove();

    // IME composing Escape does not stop TTS
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true, cancelable: true }));
    expect(manager.getSnapshot().activeId).toBe("m1");

    // Non-blocking Base UI tooltip / [data-popup-open] on trigger does NOT block Escape
    const trigger = document.createElement("button");
    trigger.setAttribute("data-popup-open", "");
    const tooltip = document.createElement("div");
    tooltip.setAttribute("data-slot", "tooltip-popup");
    document.body.append(trigger, tooltip);

    const bubbleSpy = vi.fn();
    window.addEventListener("keydown", bubbleSpy);
    const escEvent = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    trigger.dispatchEvent(escEvent);
    window.removeEventListener("keydown", bubbleSpy);
    trigger.remove();
    tooltip.remove();

    expect(cancel).toHaveBeenCalled();
    expect(escEvent.defaultPrevented).toBe(true);
    expect(bubbleSpy).not.toHaveBeenCalled();
    expect(manager.getSnapshot()).toEqual({ activeId: null, status: "idle", errorId: null });
  });

  it("recovers cleanly when createUtterance throws and makes unsubscribe idempotent", async () => {
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => ({ speak: vi.fn(), cancel: vi.fn(), getVoices: () => [] }),
      createUtterance: () => {
        throw new Error("utterance ctor failed");
      },
    });
    expect(manager.speak("m-throw", "Boom", { locale: "en", scopeKey: "t1" })).toBe("error");
    expect(manager.getSnapshot()).toEqual({ activeId: null, status: "idle", errorId: "m-throw" });

    // Double-unsubscribing one subscriber must not drop another subscriber's refcount
    const { synth } = createFakeSynth();
    const m2 = createReadAloudManager({
      getSpeechSynthesis: () => synth,
      createUtterance: (text) => new FakeUtterance(text),
    });
    const unsubA = m2.subscribe("t2", () => {});
    const unsubB = m2.subscribe("t2", () => {});
    m2.speak("m2", "Stay active", { locale: "en", scopeKey: "t2" });
    unsubA();
    unsubA();
    await Promise.resolve();
    expect(m2.getSnapshot().activeId).toBe("m2");
    unsubB();
    await Promise.resolve();
    expect(m2.getSnapshot().activeId).toBeNull();
  });

  it("stops cleanly when last scope subscriber unmounts (after microtask), but survives same-tick swap", async () => {
    const { synth } = createFakeSynth();
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => synth,
      createUtterance: (text) => new FakeUtterance(text),
    });

    const unsub1 = manager.subscribe("t1", () => {});
    manager.speak("m1", "Keep speaking across swap", { locale: "en", scopeKey: "t1" });

    // Same-tick swap (StrictMode / AssistantMessageTimelineRow <-> AssistantMetaTimelineRow)
    unsub1();
    const unsub2 = manager.subscribe("t1", () => {});
    await Promise.resolve();
    expect(manager.getSnapshot().activeId).toBe("m1");

    // Final unmount stops playback after microtask
    unsub2();
    await Promise.resolve();
    expect(manager.getSnapshot().activeId).toBeNull();
  });

  it("surfaces real synthesis errors cleanly while ignoring canceled/interrupted", () => {
    const { synth, spoken } = createFakeSynth();
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => synth,
      createUtterance: (text) => new FakeUtterance(text),
    });

    manager.speak("m1", "Test error handling", { locale: "en", scopeKey: "t1" });
    spoken.at(-1)!.onerror?.({ error: "synthesis-failed" });
    expect(manager.getSnapshot()).toEqual({ activeId: null, status: "idle", errorId: "m1" });

    // Retry clears errorId and starts cleanly
    manager.speak("m1", "Test error handling", { locale: "en", scopeKey: "t1" });
    expect(manager.getSnapshot()).toEqual({ activeId: "m1", status: "speaking", errorId: null });
  });
});
