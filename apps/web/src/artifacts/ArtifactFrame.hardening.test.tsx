// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ArtifactRender } from "@goat2/contracts-rs";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "@goat2/client";
import { ArtifactFrame } from "./ArtifactFrame.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const RENDER: ArtifactRender = {
  renderUrl: "/api/artifacts/render/tok-raf/index.html",
  expiresAt: 0,
  artifactId: "art-raf",
  version: 1,
  versionId: "v-1",
  contentSha256: "abc",
  frameGeneration: 1,
  capabilities: { storage: false },
  bridgeHandle: undefined as unknown as string,
};

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ArtifactFrame zero-exfil attributes and double-rAF flicker-free reveal", () => {
  it("applies strict permissions policy and waits for two animation frames before revealing after load", async () => {
    const rafQueue = new Map<number, FrameRequestCallback>();
    let nextRafId = 1;
    const origRaf = window.requestAnimationFrame;
    const origCaf = window.cancelAnimationFrame;
    window.requestAnimationFrame = (cb: FrameRequestCallback) => {
      const id = nextRafId++;
      rafQueue.set(id, cb);
      return id;
    };
    window.cancelAnimationFrame = (id: number) => {
      rafQueue.delete(id);
    };
    cleanups.push(() => {
      window.requestAnimationFrame = origRaf;
      window.cancelAnimationFrame = origCaf;
    });

    const client = {
      command: vi.fn().mockResolvedValue({
        type: "command_result",
        reqId: "r-1",
        ok: true,
        value: { artifactRender: RENDER },
      }),
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });

    await act(async () => {
      root.render(
        createElement(ArtifactFrame, {
          client: client as never,
          artifact: { artifactId: "art-raf", machine: null },
          version: 1,
          title: "Interactive chart",
          storage: false,
        }),
      );
      await Promise.resolve();
    });

    const iframe = host.querySelector<HTMLIFrameElement>("iframe[data-artifact-frame]");
    expect(iframe).not.toBeNull();
    expect(iframe?.getAttribute("sandbox")).toBe("allow-scripts allow-forms");
    expect(iframe?.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(iframe?.getAttribute("allow")).toBe(ARTIFACT_IFRAME_PERMISSIONS_POLICY);
    expect(iframe?.getAttribute("data-shown")).toBe("false");

    // Fire load: frame must still remain hidden until two animation frames settle.
    act(() => {
      iframe?.dispatchEvent(new Event("load"));
    });
    expect(iframe?.getAttribute("data-shown")).toBe("false");
    expect(rafQueue.size).toBe(1);

    // Flush 1st rAF: still hidden, 2nd rAF scheduled.
    act(() => {
      const [id, cb] = [...rafQueue.entries()][0]!;
      rafQueue.delete(id);
      cb(16);
    });
    expect(iframe?.getAttribute("data-shown")).toBe("false");
    expect(rafQueue.size).toBe(1);

    // Flush 2nd rAF: frame reveals cleanly without flash.
    act(() => {
      const [id, cb] = [...rafQueue.entries()][0]!;
      rafQueue.delete(id);
      cb(32);
    });
    expect(iframe?.getAttribute("data-shown")).toBe("true");
  });
});
