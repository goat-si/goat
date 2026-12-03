// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerVoiceControl } from "./ComposerVoiceControl.tsx";
import { transcribeSpeechAudio } from "../../components/chat/ComposerVoiceButton.tsx";

vi.mock("../../components/chat/ComposerVoiceButton.tsx", () => ({
  ComposerVoiceButton: ({ onClick, disabled }: { onClick: () => void; disabled?: boolean }) => createElement("button", { onClick, disabled }, "Voice"),
  transcribeSpeechAudio: vi.fn(),
}));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let stopped: ReturnType<typeof vi.fn>;
let instance: FakeRecorder;
class FakeRecorder {
  state: RecordingState = "inactive";
  mimeType = "audio/webm";
  ondataavailable: ((event: { data: Blob }) => void) | null = null;
  onstop: (() => void) | null = null;
  onerror: (() => void) | null = null;
  constructor() { instance = this; }
  start() { this.state = "recording"; }
  stop() { this.state = "inactive"; this.ondataavailable?.({ data: new Blob(["audio"]) }); this.onstop?.(); }
}
const tick = async () => { await act(async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); }); };
const click = (selector: string) => act(() => host.querySelector<HTMLButtonElement>(selector)!.click());

beforeEach(() => {
  host = document.createElement("div"); document.body.appendChild(host); root = createRoot(host);
  stopped = vi.fn();
  vi.stubGlobal("MediaRecorder", FakeRecorder);
  vi.stubGlobal("AudioContext", class {
    decodeAudioData = vi.fn(async () => ({ length: 4, sampleRate: 24000, numberOfChannels: 1, getChannelData: () => new Float32Array([0.5, -0.5, 0.25, 0]) }));
    close = vi.fn(async () => {});
  });
  Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: vi.fn(async () => ({ getTracks: () => [{ stop: stopped }] })) } });
  Object.defineProperty(Blob.prototype, "arrayBuffer", { configurable: true, value: vi.fn(async () => new ArrayBuffer(4)) });
  vi.mocked(transcribeSpeechAudio).mockReset();
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); vi.useRealTimers(); });

describe("ComposerVoiceControl", () => {
  it("records, stops tracks, sends raw PCM16 and inserts a nonempty transcript", async () => {
    const insert = vi.fn();
    vi.mocked(transcribeSpeechAudio).mockResolvedValue({ ok: true, text: "hello", accelerator: "cpu", fallbackActive: false, totalBytes: 8 });
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button"); await tick();
    expect(host.textContent).toContain("Listening");
    click('[aria-label="Confirm voice text"]'); await tick();
    expect(stopped).toHaveBeenCalledOnce();
    const request = vi.mocked(transcribeSpeechAudio).mock.calls[0]![0];
    expect(request.sampleRateHz).toBe(24000);
    expect(atob(request.audioBase64).slice(0, 4)).not.toBe("RIFF");
    expect(atob(request.audioBase64).length % 2).toBe(0);
    expect(insert).toHaveBeenCalledWith("hello");
  });
  it("cancels with Escape and ignores late microphone access", async () => {
    let grant!: (value: unknown) => void;
    vi.mocked(navigator.mediaDevices.getUserMedia).mockImplementation(() => new Promise((resolve) => { grant = resolve as typeof grant; }));
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button");
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    await act(async () => { grant({ getTracks: () => [{ stop: stopped }] }); await Promise.resolve(); });
    expect(stopped).toHaveBeenCalledOnce();
    expect(insert).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Voice");
  });
  it("ignores a late transcription after scope change and surfaces failures and empty results", async () => {
    let finish!: (value: Awaited<ReturnType<typeof transcribeSpeechAudio>>) => void;
    vi.mocked(transcribeSpeechAudio).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click("button"); await tick(); click('[aria-label="Confirm voice text"]'); await tick();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "two", onTranscript: insert })));
    await act(async () => { finish({ ok: true, text: "stale", accelerator: "cpu", fallbackActive: false, totalBytes: 1 }); await Promise.resolve(); });
    expect(insert).not.toHaveBeenCalled();
    // A keyed parent remounts the control on scope changes.
    act(() => root.render(createElement(ComposerVoiceControl, { key: "fresh", scopeKey: "two", onTranscript: insert })));
    vi.mocked(transcribeSpeechAudio).mockResolvedValueOnce({ ok: false, code: "failed", message: "Service failed" });
    click("button"); await tick(); click('[aria-label="Confirm voice text"]'); await tick();
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Service failed");
    vi.mocked(transcribeSpeechAudio).mockResolvedValueOnce({ ok: true, text: "  ", accelerator: "cpu", fallbackActive: false, totalBytes: 1 });
    click("button"); await tick(); click('[aria-label="Confirm voice text"]'); await tick();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("No speech");
    expect(insert).not.toHaveBeenCalled();
  });
  it("automatically stops after five minutes", async () => {
    vi.useFakeTimers();
    vi.mocked(transcribeSpeechAudio).mockResolvedValue({ ok: false, code: "failed", message: "Service failed" });
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick();
    act(() => vi.advanceTimersByTime(300000)); await tick();
    expect(instance.state).toBe("inactive");
    expect(stopped).toHaveBeenCalledOnce();
  });
  it("releases recording on unmount without transcribing", async () => {
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click("button"); await tick();
    act(() => root.render(null));
    expect(stopped).toHaveBeenCalledOnce();
    expect(instance.state).toBe("inactive");
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
  });
  it("cancels an active transcription when disabled and never inserts late text", async () => {
    let finish!: (value: Awaited<ReturnType<typeof transcribeSpeechAudio>>) => void;
    vi.mocked(transcribeSpeechAudio).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", disabled: false, onTranscript: insert })));
    click("button"); await tick(); click('[aria-label="Confirm voice text"]'); await tick();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", disabled: true, onTranscript: insert })));
    expect(host.textContent).toContain("Voice");
    await act(async () => { finish({ ok: true, text: "late", accelerator: "cpu", fallbackActive: false, totalBytes: 1 }); await Promise.resolve(); });
    expect(insert).not.toHaveBeenCalled();
  });
});
