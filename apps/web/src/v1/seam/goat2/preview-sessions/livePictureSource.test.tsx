// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import type { PreviewFrameNoPicture } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { useLiveDesktopFrame } from "./livePictureSource.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("useLiveDesktopFrame", () => {
  it("forwards frame options, resubscribes safely, avoids render-phase updates under StrictMode, and clears stale frames on restart", async () => {
    const callbacks: Array<(event: PreviewFrameNoPicture) => void> = [];
    const unsubscribes: ReturnType<typeof vi.fn>[] = [];
    const subscribe = vi.fn((_options: unknown, callback: (event: PreviewFrameNoPicture) => void) => {
      callbacks.push(callback);
      const off = vi.fn();
      unsubscribes.push(off);
      return off;
    });
    const client = { subscribePreviewFrames: subscribe } as unknown as HostClient;
    const container = document.createElement("div");
    const root = createRoot(container);
    let renders = 0;
    function Probe({ width, watching = true }: { width?: number; watching?: boolean }) {
      renders++;
      const event = useLiveDesktopFrame(
        client,
        { threadId: "t" },
        watching,
        width === undefined ? {} : { maxWidth: width, frameIntervalMs: 900 },
      );
      return <span>{event?.type ?? "empty"}</span>;
    }
    try {
      await act(async () => root.render(<StrictMode><Probe /></StrictMode>));
      expect(renders).toBe(2);
      expect(subscribe).toHaveBeenLastCalledWith(
        expect.objectContaining({ maxWidth: 480, frameIntervalMs: 500 }),
        expect.any(Function),
        expect.any(Function),
      );
      const stale = callbacks.at(-1);
      const before = renders;
      await act(async () => root.render(<StrictMode><Probe width={240} /></StrictMode>));
      expect(renders - before).toBe(2);
      expect(subscribe).toHaveBeenLastCalledWith(
        expect.objectContaining({ maxWidth: 240, frameIntervalMs: 900 }),
        expect.any(Function),
        expect.any(Function),
      );
      expect(unsubscribes.some((off) => off.mock.calls.length > 0)).toBe(true);
      await act(async () => stale?.({ type: "no_picture", reason: "private" } as PreviewFrameNoPicture));
      expect(container.textContent).toBe("empty");
      await act(async () => callbacks.at(-1)?.({ type: "no_picture", reason: "private" } as PreviewFrameNoPicture));
      expect(container.textContent).toBe("no_picture");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={false} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={true} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.unmount());
      await act(async () => callbacks.at(-1)?.({ type: "no_picture", reason: "private" } as PreviewFrameNoPicture));
    } finally {
      await act(async () => root.unmount());
    }
  });
});
