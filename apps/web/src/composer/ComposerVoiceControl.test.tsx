// @vitest-environment jsdom
// The after-stop path (no host relay): the whole recording goes to POST /api/speech/transcribe as raw PCM16.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerVoiceControl } from "./ComposerVoiceControl.tsx";
import { transcribeSpeechAudio } from "../components/chat/ComposerVoiceButton.tsx";
import { installFakeMicrophone, type FakeMicrophone } from "../voice/voiceTestFakes.ts";
import { VOICE_PREFERENCES_STORAGE_KEY, writeVoicePreferences, DEFAULT_VOICE_PREFERENCES } from "../voice/voicePreferences.ts";

vi.mock("../components/chat/ComposerVoiceButton.tsx", () => ({
  ComposerVoiceButton: ({ onClick, disabled }: { onClick: () => void; disabled?: boolean }) => createElement("button", { onClick, disabled, "data-composer-voice-button": "", "data-voice-state": "ready" }, "Voice"),
  transcribeSpeechAudio: vi.fn(),
}));
vi.mock("../voice/pcmCaptureWorkletUrl.ts", () => ({ default: "/assets/pcm-capture-worklet.js" }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let mic: FakeMicrophone;
const tick = async () => { await act(async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); }); };
const click = (selector: string) => act(() => host.querySelector<HTMLButtonElement>(selector)!.click());
const ok = (text: string) => ({ ok: true as const, text, accelerator: "cpu", fallbackActive: false, totalBytes: 8 });

beforeEach(() => {
  host = document.createElement("div"); document.body.appendChild(host); root = createRoot(host);
  mic = installFakeMicrophone();
  vi.mocked(transcribeSpeechAudio).mockReset();
  localStorage.clear();
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); vi.useRealTimers(); localStorage.clear(); });

describe("ComposerVoiceControl", () => {
  it("records, stops tracks, sends raw PCM16 and inserts a nonempty transcript", async () => {
    const insert = vi.fn();
    vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("hello"));
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button"); await tick();
    expect(host.textContent).toContain("Listening");
    act(() => mic.speak(0.5));
    click('[aria-label="Confirm voice text"]'); await tick();
    expect(mic.stopped).toHaveBeenCalledOnce();
    const request = vi.mocked(transcribeSpeechAudio).mock.calls[0]![0];
    expect(request.sampleRateHz).toBe(24000);
    expect(atob(request.audioBase64).slice(0, 4)).not.toBe("RIFF");
    expect(atob(request.audioBase64).length).toBe(24_000);
    expect(insert).toHaveBeenCalledWith("hello");
  });
  it("skips the cold microphone's leading digital silence", async () => {
    vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("hi"));
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick();
    act(() => mic.worklet!.port.onmessage?.({ data: { type: "samples", samples: new Float32Array(4800) } }));
    act(() => mic.speak(0.1));
    click('[aria-label="Confirm voice text"]'); await tick();
    expect(atob(vi.mocked(transcribeSpeechAudio).mock.calls[0]![0].audioBase64).length).toBe(4_800);
  });
  it("cancels with Escape and ignores late microphone access", async () => {
    let grant!: (value: unknown) => void;
    vi.mocked(navigator.mediaDevices.getUserMedia).mockImplementation(() => new Promise((resolve) => { grant = resolve as typeof grant; }));
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button");
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    await act(async () => { grant({ getTracks: () => [{ stop: mic.stopped }] }); await Promise.resolve(); });
    await tick();
    expect(mic.stopped).toHaveBeenCalledOnce();
    expect(insert).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Voice");
  });
  it("ignores a late transcription after scope change and surfaces failures and empty results", async () => {
    let finish!: (value: Awaited<ReturnType<typeof transcribeSpeechAudio>>) => void;
    vi.mocked(transcribeSpeechAudio).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "two", onTranscript: insert })));
    await act(async () => { finish(ok("stale")); await Promise.resolve(); });
    expect(insert).not.toHaveBeenCalled();
    // A keyed parent remounts the control on scope changes.
    act(() => root.render(createElement(ComposerVoiceControl, { key: "fresh", scopeKey: "two", onTranscript: insert })));
    vi.mocked(transcribeSpeechAudio).mockResolvedValueOnce({ ok: false, code: "failed", message: "Service failed" });
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Service failed");
    vi.mocked(transcribeSpeechAudio).mockResolvedValueOnce(ok("  "));
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("No speech");
    expect(insert).not.toHaveBeenCalled();
  });
  it("says no audio was captured when the microphone stayed silent", async () => {
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick();
    click('[aria-label="Confirm voice text"]'); await tick();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("No audio was captured");
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
  });
  it("stops and says no sound is reaching GOAT when the microphone gives only silence for four seconds", async () => {
    vi.useFakeTimers();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick();
    act(() => mic.worklet!.port.onmessage?.({ data: { type: "samples", samples: new Float32Array(2048) } }));
    act(() => vi.advanceTimersByTime(4_000)); await tick();
    expect(mic.stopped).toHaveBeenCalledOnce();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("No sound is reaching GOAT from the microphone");
    expect(host.textContent).toContain("Voice");
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
  });
  it("automatically stops after five minutes", async () => {
    vi.mocked(transcribeSpeechAudio).mockResolvedValue({ ok: false, code: "failed", message: "Service failed" });
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick();
    act(() => mic.speak(301)); await tick();
    expect(mic.stopped).toHaveBeenCalledOnce();
    expect(atob(vi.mocked(transcribeSpeechAudio).mock.calls[0]![0].audioBase64).length).toBe(300 * 24_000 * 2);
  });
  it("releases recording on unmount without transcribing", async () => {
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick();
    act(() => root.render(null));
    expect(mic.stopped).toHaveBeenCalledOnce();
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
  });
  it("cancels an active transcription when disabled and never inserts late text", async () => {
    let finish!: (value: Awaited<ReturnType<typeof transcribeSpeechAudio>>) => void;
    vi.mocked(transcribeSpeechAudio).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", disabled: false, onTranscript: insert })));
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", disabled: true, onTranscript: insert })));
    expect(host.textContent).toContain("Voice");
    await act(async () => { finish(ok("late")); await Promise.resolve(); });
    expect(insert).not.toHaveBeenCalled();
  });
  it("P1-6: aborts the in-flight HTTP transcription signal on Cancel, Escape, scopeKey change, and unmount", async () => {
    const signals: Array<AbortSignal | undefined> = [];
    vi.mocked(transcribeSpeechAudio).mockImplementation((req) => {
      const sig = (req as { readonly signal?: AbortSignal }).signal;
      signals.push(sig);
      return new Promise((_resolve, reject) => {
        sig?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
      });
    });

    // 1. Cancel button aborts signal
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "s1", onTranscript: vi.fn() })));
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    expect(signals[0]).toBeInstanceOf(AbortSignal);
    expect(signals[0]?.aborted).toBe(false);
    click('[aria-label="Cancel voice recording (Escape)"]'); await tick();
    expect(signals[0]?.aborted).toBe(true);
    expect(host.querySelector('[role="alert"]')).toBeNull();

    // 2. Escape aborts signal
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    expect(signals[1]?.aborted).toBe(false);
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    await tick();
    expect(signals[1]?.aborted).toBe(true);

    // 3. scopeKey change aborts signal
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    expect(signals[2]?.aborted).toBe(false);
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "s2", onTranscript: vi.fn() })));
    await tick();
    expect(signals[2]?.aborted).toBe(true);

    // 4. Unmount aborts signal
    click("button"); await tick(); act(() => mic.speak(0.1)); click('[aria-label="Confirm voice text"]'); await tick();
    expect(signals[3]?.aborted).toBe(false);
    act(() => root.render(null));
    await tick();
    expect(signals[3]?.aborted).toBe(true);
  });
});

describe("ComposerVoiceControl dictation preferences", () => {
  const stopButton = '[aria-label="Confirm voice text"], [aria-label="Stop recording"]';

  it("sends the input language chosen in Settings to transcription", async () => {
    localStorage.setItem(VOICE_PREFERENCES_STORAGE_KEY, JSON.stringify({ language: "ko", pushToTalkEnabled: false, transcribeAfterStop: true }));
    vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("안녕하세요"));
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick(); act(() => mic.speak(0.1));
    click(stopButton); await tick();
    expect(vi.mocked(transcribeSpeechAudio).mock.calls[0]![0].locale).toBe("ko-KR");
  });

  it("keeps the browser language when Settings says automatic or the stored value is malformed", async () => {
    localStorage.setItem(VOICE_PREFERENCES_STORAGE_KEY, "{not json");
    vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("hi"));
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick(); act(() => mic.speak(0.1));
    click(stopButton); await tick();
    expect(vi.mocked(transcribeSpeechAudio).mock.calls[0]![0].locale).toBe(navigator.language || "en-US");
  });

  it("with automatic transcription off, keeps the recording after stop and transcribes it only when asked", async () => {
    localStorage.setItem(VOICE_PREFERENCES_STORAGE_KEY, JSON.stringify({ language: "auto", pushToTalkEnabled: false, transcribeAfterStop: false }));
    vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("held words"));
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button"); await tick(); act(() => mic.speak(0.5));
    click(stopButton); await tick();
    expect(mic.stopped).toHaveBeenCalledOnce();
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Recording ready");
    click('[aria-label="Transcribe recording"]'); await tick();
    expect(transcribeSpeechAudio).toHaveBeenCalledOnce();
    expect(atob(vi.mocked(transcribeSpeechAudio).mock.calls[0]![0].audioBase64).length).toBe(24_000);
    expect(insert).toHaveBeenCalledWith("held words");
    expect(host.textContent).toBe("Voice");
  });

  it("with automatic transcription off, a failed transcription keeps the recording so it can be sent again, and Cancel drops it", async () => {
    writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, transcribeAfterStop: false });
    vi.mocked(transcribeSpeechAudio).mockResolvedValueOnce({ ok: false, code: "failed", message: "Service failed" });
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button"); await tick(); act(() => mic.speak(0.1));
    click(stopButton); await tick();
    click('[aria-label="Transcribe recording"]'); await tick();
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Service failed");
    expect(host.querySelector('[aria-label="Transcribe recording"]')).not.toBeNull();
    click('[aria-label="Cancel voice recording (Escape)"]'); await tick();
    expect(host.textContent).toBe("Voice");
    expect(transcribeSpeechAudio).toHaveBeenCalledOnce();
    expect(insert).not.toHaveBeenCalled();
  });

  it("Escape cancels the running recording and keeps one that waits in another composer", async () => {
    writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, transcribeAfterStop: false });
    act(() => root.render(["one", "two"].map((id) => createElement("section", { key: id, id }, createElement(ComposerVoiceControl, { scopeKey: id, onTranscript: vi.fn() })))));
    click("#one button"); await tick(); act(() => mic.speak(0.1));
    click("#two button"); await tick();
    expect(host.querySelector("#one")!.textContent).toContain("Recording ready");
    act(() => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    expect(host.querySelector("#two")!.textContent).toBe("Voice");
    expect(host.querySelector("#one")!.textContent).toContain("Recording ready");
  });

  describe("push-to-talk", () => {
    let editor: HTMLTextAreaElement;
    const composer = () => {
      // The control lives inside the composer form, next to the prompt editor.
      act(() => root.unmount());
      const form = document.createElement("div");
      form.setAttribute("data-chat-composer-form", "true");
      editor = document.createElement("textarea");
      const slot = document.createElement("div");
      form.append(editor, slot);
      host.append(form);
      root = createRoot(slot);
      act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    };
    const key = (type: "keydown" | "keyup", target: EventTarget, init: KeyboardEventInit) => {
      const event = new KeyboardEvent(type, { bubbles: true, cancelable: true, ...init });
      act(() => { target.dispatchEvent(event); });
      return event;
    };
    const chord = (type: "keydown" | "keyup", target: EventTarget, init: KeyboardEventInit = {}) =>
      key(type, target, { key: "Y", code: "KeyY", ctrlKey: true, shiftKey: true, ...init });

    it("records while the default shortcut is held in this composer and transcribes on release", async () => {
      writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true });
      vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("spoken"));
      composer();
      const down = chord("keydown", editor); await tick();
      expect(down.defaultPrevented).toBe(true);
      expect(host.textContent).toContain("Listening");
      expect(chord("keydown", editor, { repeat: true }).defaultPrevented).toBe(true);
      act(() => mic.speak(0.1));
      chord("keyup", editor); await tick();
      expect(mic.stopped).toHaveBeenCalledOnce();
      expect(transcribeSpeechAudio).toHaveBeenCalledOnce();
    });

    it("does nothing while the preference is off, outside the composer, or with other modifiers", async () => {
      composer();
      chord("keydown", editor); await tick();
      expect(host.textContent).toBe("Voice");
      // Turning it on in Settings reaches the open composer without a reload.
      act(() => writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true }));
      const outside = document.createElement("textarea");
      document.body.append(outside);
      expect(chord("keydown", outside).defaultPrevented).toBe(false);
      chord("keydown", editor, { altKey: true }); await tick();
      outside.remove();
      expect(host.textContent).toBe("Voice");
      chord("keydown", editor); await tick();
      expect(host.textContent).toContain("Listening");
    });

    it("drops a press released before the microphone opens", async () => {
      writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true });
      let grant!: (value: unknown) => void;
      vi.mocked(navigator.mediaDevices.getUserMedia).mockImplementation(() => new Promise((resolve) => { grant = resolve as typeof grant; }));
      composer();
      chord("keydown", editor);
      chord("keyup", editor);
      await act(async () => { grant({ getTracks: () => [{ stop: mic.stopped }] }); await Promise.resolve(); });
      await tick();
      expect(mic.stopped).toHaveBeenCalledOnce();
      expect(transcribeSpeechAudio).not.toHaveBeenCalled();
      expect(host.textContent).toBe("Voice");
    });

    it("stops a held recording on release even after push-to-talk was turned off while it was held", async () => {
      writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true });
      vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("spoken"));
      composer();
      chord("keydown", editor); await tick();
      expect(host.textContent).toContain("Listening");
      act(() => mic.speak(0.1));
      // Settings › Voice in another window turns push-to-talk off while the shortcut is held here.
      act(() => writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: false }));
      chord("keyup", editor); await tick();
      expect(mic.stopped).toHaveBeenCalledOnce();
      expect(transcribeSpeechAudio).toHaveBeenCalledOnce();
    });

    it("starts while an IME is composing and leaves its plain Space and Enter alone", async () => {
      writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true });
      composer();
      for (const code of ["Space", "Enter", "KeyY"]) {
        expect(key("keydown", editor, { key: "Process", code, isComposing: true }).defaultPrevented).toBe(false);
      }
      await tick();
      expect(host.textContent).toBe("Voice");
      expect(chord("keydown", editor, { key: "Process", isComposing: true }).defaultPrevented).toBe(true); await tick();
      expect(host.textContent).toContain("Listening");
    });

    it("records with a chosen shortcut until it is pressed again in toggle mode", async () => {
      writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true, shortcut: "f4", shortcutMode: "toggle" });
      vi.mocked(transcribeSpeechAudio).mockResolvedValue(ok("spoken"));
      composer();
      expect(chord("keydown", editor).defaultPrevented).toBe(false);
      const f4 = { key: "F4", code: "F4" };
      key("keydown", editor, f4); await tick();
      key("keyup", editor, f4);
      act(() => { window.dispatchEvent(new Event("blur")); }); await tick();
      act(() => mic.speak(0.1));
      key("keydown", editor, { ...f4, repeat: true });
      expect(host.textContent).toContain("Listening");
      key("keydown", editor, f4); await tick();
      expect(transcribeSpeechAudio).toHaveBeenCalledOnce();
    });
  });
});
