import { describe, expect, it, vi } from "vitest";
import { createCanvasFrameSink } from "./frame.ts";

describe("createCanvasFrameSink", () => {
  it("acquires a low-latency opaque 2D context once per sink", () => {
    const context = { drawImage: vi.fn() };
    const getContext = vi.fn(() => context);
    const canvas = { width: 1, height: 1, getContext } as unknown as HTMLCanvasElement;
    const onFrame = vi.fn();
    const sink = createCanvasFrameSink(canvas, onFrame);

    expect(sink.present(canvas, 390, 844)).toBe(true);
    expect(sink.present(canvas, 390, 844)).toBe(true);
    expect(getContext).toHaveBeenCalledTimes(1);
    expect(getContext).toHaveBeenCalledWith("2d", { alpha: false, desynchronized: true });
    expect(context.drawImage).toHaveBeenCalledTimes(2);
    expect(onFrame).toHaveBeenCalledTimes(2);
  });

  it("falls back to plain getContext('2d') if options are unsupported", () => {
    const context = { drawImage: vi.fn() };
    const getContext = vi
      .fn()
      .mockReturnValueOnce(null)
      .mockReturnValueOnce(context);
    const canvas = { width: 1, height: 1, getContext } as unknown as HTMLCanvasElement;
    const sink = createCanvasFrameSink(canvas);

    expect(sink.present(canvas, 100, 200)).toBe(true);
    expect(getContext).toHaveBeenCalledTimes(2);
    expect(getContext).toHaveBeenNthCalledWith(1, "2d", { alpha: false, desynchronized: true });
    expect(getContext).toHaveBeenNthCalledWith(2, "2d");
  });
});
