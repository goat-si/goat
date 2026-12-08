// @vitest-environment jsdom
// What a person sees while dictating with the local engine: the recorder shows "Listening live" with the elapsed time
// and the words recognized so far, and Confirm inserts the final transcript (GOAT 1 ComposerVoiceRecorderBar.tsx:54-58,
// 137-145 @ 916b5ccc1b2). A broken live stream falls back to transcribing the whole recording after stop (GOAT 1
// useComposerVoiceController.ts:362-376).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerVoiceControl } from "./ComposerVoiceControl.tsx";
import { transcribeSpeechAudio } from "../../components/chat/ComposerVoiceButton.tsx";
import { FakeSocket, installFakeMicrophone, type FakeMicrophone } from "../../../../voice/voiceTestFakes.ts";
import { DEFAULT_VOICE_PREFERENCES, writeVoicePreferences } from "../../../../voice/voicePreferences.ts";

vi.mock("../../components/chat/ComposerVoiceButton.tsx", () => ({
  ComposerVoiceButton: ({ onClick, disabled }: { onClick: () => void; disabled?: boolean }) => createElement("button", { onClick, disabled, "data-testid": "mic" }, "Voice"),
  transcribeSpeechAudio: vi.fn(),
}));
vi.mock("../../../../voice/pcmCaptureWorkletUrl.ts", () => ({ default: "/assets/pcm-capture-worklet.js" }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let mic: FakeMicrophone;
let host: HTMLDivElement;
let root: Root;
const sockets = FakeSocket.instances;

const tick = async () => { await act(async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); }); };
const click = (selector: string) => act(() => host.querySelector<HTMLButtonElement>(selector)!.click());
beforeEach(() => {
  host = document.createElement("div"); document.body.appendChild(host); root = createRoot(host);
  sockets.length = 0; mic = installFakeMicrophone();
  (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ ticket: "ticket-1" }), { status: 200, headers: { "Content-Type": "application/json" } })));
  vi.stubGlobal("WebSocket", FakeSocket);
  vi.mocked(transcribeSpeechAudio).mockReset();
  localStorage.clear();
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); delete (window as { goat2Host?: unknown }).goat2Host; localStorage.clear(); });

describe("ComposerVoiceControl live dictation", () => {
  it("shows the words recognized so far while listening and inserts the final transcript", async () => {
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click('[data-testid="mic"]'); await tick();
    const socket = sockets[0]!;
    expect(socket.url).toMatch(/^ws:\/\/127\.0\.0\.1:47123\/ws\/speech\/voice-[0-9a-f]{32}\?ticket=ticket-1$/);
    expect(socket.controls()[0]).toMatchObject({ type: "start", sampleRateHz: 16000 });
    socket.emit({ type: "ready", sessionId: "s", sampleRateHz: 16000, maxBufferedBytes: 131072, accelerator: "cpu" });
    mic.speak(1); await tick();
    expect(socket.binaryBytes()).toBe(32_000);
    act(() => socket.emit({ type: "partial", sessionId: "s", text: "hello wor", accelerator: "cpu" }));
    expect(host.textContent).toContain("Listening live · 0:01");
    expect(host.textContent).toContain("Transcribes on this device");
    expect(host.querySelector('[aria-live="polite"]')?.textContent).toBe("hello wor");

    click('[aria-label="Confirm voice text"]'); await tick();
    expect(mic.stopped).toHaveBeenCalledOnce();
    expect(socket.controls().at(-1)).toEqual({ type: "finish" });
    expect(host.textContent).toContain("Transcribing");
    await act(async () => { socket.emit({ type: "final", sessionId: "s", text: "hello world", totalBytes: 32000, accelerator: "cpu" }); await Promise.resolve(); });
    await tick();
    expect(insert).toHaveBeenCalledWith("hello world");
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Voice");
  });

  it("tells the host to drop the session when the person cancels", async () => {
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click('[data-testid="mic"]'); await tick();
    const socket = sockets[0]!;
    socket.emit({ type: "ready", sessionId: "s", sampleRateHz: 16000, maxBufferedBytes: 131072, accelerator: "cpu" });
    act(() => mic.speak(1));
    click('[aria-label="Cancel voice recording (Escape)"]'); await tick();
    expect(socket.controls().at(-1)).toEqual({ type: "cancel" });
    expect(mic.stopped).toHaveBeenCalledOnce();
    expect(host.textContent).toBe("Voice");
  });

  it("sends the last partial second before finishing, so trailing words reach the host", async () => {
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click('[data-testid="mic"]'); await tick();
    const socket = sockets[0]!;
    socket.emit({ type: "ready", sessionId: "s", sampleRateHz: 16000, maxBufferedBytes: 131072, accelerator: "cpu" });
    act(() => mic.speak(1.5)); await tick();
    expect(socket.binaryBytes()).toBe(32_000);
    click('[aria-label="Confirm voice text"]'); await tick();
    expect(socket.binaryBytes()).toBe(48_000);
    const last = socket.sent.at(-1);
    expect(typeof last === "string" ? JSON.parse(last) : last).toEqual({ type: "finish" });
  });

  it("cancelling while the host transcribes drops the session and inserts nothing", async () => {
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click('[data-testid="mic"]'); await tick();
    const socket = sockets[0]!;
    socket.emit({ type: "ready", sessionId: "s", sampleRateHz: 16000, maxBufferedBytes: 131072, accelerator: "cpu" });
    act(() => mic.speak(1)); await tick();
    click('[aria-label="Confirm voice text"]'); await tick();
    expect(host.textContent).toContain("Transcribing");
    click('[aria-label="Cancel voice recording (Escape)"]'); await tick();
    expect(socket.controls().at(-1)).toEqual({ type: "cancel" });
    act(() => socket.emit({ type: "final", sessionId: "s", text: "late", totalBytes: 32000, accelerator: "cpu" })); await tick();
    expect(insert).not.toHaveBeenCalled();
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
    expect(host.textContent).toBe("Voice");
  });

  it("transcribes the whole recording after stop when the live stream breaks", async () => {
    const insert = vi.fn();
    vi.mocked(transcribeSpeechAudio).mockResolvedValue({ ok: true, text: "from the full recording", accelerator: "cpu", fallbackActive: false, totalBytes: 8 });
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click('[data-testid="mic"]'); await tick();
    const socket = sockets[0]!;
    socket.emit({ type: "ready", sessionId: "s", sampleRateHz: 16000, maxBufferedBytes: 131072, accelerator: "cpu" });
    mic.speak(1); await tick();
    act(() => socket.emit({ type: "backpressure", sessionId: "s", bufferedBytes: 131072, limitBytes: 131072, droppedBytes: 32000 }));
    click('[aria-label="Confirm voice text"]'); await tick();
    expect(transcribeSpeechAudio).toHaveBeenCalledOnce();
    const request = vi.mocked(transcribeSpeechAudio).mock.calls[0]![0];
    expect(request.sampleRateHz).toBe(24000);
    expect(atob(request.audioBase64).length).toBe(48_000);
    expect(insert).toHaveBeenCalledWith("from the full recording");
  });

  it("starts the live stream in the input language chosen in Settings", async () => {
    writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, language: "ko" });
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: vi.fn() })));
    click('[data-testid="mic"]'); await tick();
    expect(sockets[0]!.controls()[0]).toEqual({ type: "start", sampleRateHz: 16000, locale: "ko-KR" });
  });

  it("with automatic transcription off, sends nothing to the host until the person asks for the transcript", async () => {
    writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, language: "ja", transcribeAfterStop: false });
    vi.mocked(transcribeSpeechAudio).mockResolvedValue({ ok: true, text: "こんにちは", accelerator: "cpu", fallbackActive: false, totalBytes: 8 });
    const insert = vi.fn();
    act(() => root.render(createElement(ComposerVoiceControl, { scopeKey: "one", onTranscript: insert })));
    click('[data-testid="mic"]'); await tick();
    mic.speak(1); await tick();
    click('[aria-label="Confirm voice text"], [aria-label="Stop recording"]'); await tick();
    expect(sockets).toHaveLength(0);
    expect(transcribeSpeechAudio).not.toHaveBeenCalled();
    click('[aria-label="Transcribe recording"]'); await tick();
    expect(vi.mocked(transcribeSpeechAudio).mock.calls[0]![0].locale).toBe("ja-JP");
    expect(insert).toHaveBeenCalledWith("こんにちは");
  });
});
