import { afterEach, expect, it, vi } from "vite-plus/test";
import { createRecordingCompositor } from "./recordingCompositor";

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("sharpens briefly, slows idle and private frames, and releases the canvas", async () => {
  const context = { drawImage: vi.fn(), save: vi.fn(), translate: vi.fn(), restore: vi.fn(), fillRect: vi.fn(), fillText: vi.fn() };
  const output = { getTracks: () => [] };
  const canvas = { width: 0, height: 0, getContext: () => context, captureStream: () => output };
  const video = { muted: false, playsInline: false, srcObject: null, readyState: 2, videoWidth: 320, videoHeight: 180,
    requestVideoFrameCallback: () => 1, cancelVideoFrameCallback: vi.fn(), play: async () => {}, pause: vi.fn() };
  const setTimeout = vi.fn((_callback: () => void, _delay: number) => 1);
  vi.stubGlobal("window", { setTimeout, clearTimeout: vi.fn() });
  vi.stubGlobal("document", { createElement: (tag: string) => tag === "canvas" ? canvas : video });
  let now = 0;
  vi.spyOn(performance, "now").mockImplementation(() => now);
  let input: ((event: { type: "private"; private: boolean }) => void) | undefined;
  const source = { getVideoTracks: () => [{ getSettings: () => ({ width: 320, height: 180 }) }] } as unknown as MediaStream;
  const compositor = await createRecordingCompositor(source, { showKeyPresses: false, showMousePresses: false, frameRate: 30 }, (listener) => { input = listener; return () => {}; });
  expect(setTimeout.mock.calls.at(-1)?.[1]).toBeCloseTo(1000 / 30);
  now = 2100;
  setTimeout.mock.calls.at(-1)?.[0]();
  expect(setTimeout.mock.calls.at(-1)?.[1]).toBe(500);
  input?.({ type: "private", private: true });
  expect(setTimeout.mock.calls.at(-1)?.[1]).toBe(500);
  input?.({ type: "private", private: false });
  expect(setTimeout.mock.calls.at(-1)?.[1]).toBeCloseTo(1000 / 30);
  compositor.dispose();
  expect([canvas.width, canvas.height]).toEqual([0, 0]);
});
