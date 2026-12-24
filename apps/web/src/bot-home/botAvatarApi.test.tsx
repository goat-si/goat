// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  clearHostedAssetBlobs,
  notifyHostedHttpReady,
  setHostedHttpSource,
} from "../hosted/hostedHttp.ts";
import { resolveBotAvatarUrl } from "./botAvatarApi.ts";
import { BotFaceDrawing } from "../face/BotFaceV1.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const VALID_AVATAR = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";

afterEach(() => {
  setHostedHttpSource(null);
  clearHostedAssetBlobs();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("Hosted web & remote machine custom bot avatars", () => {
  it("tunnels /api/bots/avatars/* into same-origin blob URLs and automatically reloads after Pen disconnect + reconnect", async () => {
    let seq = 0;
    const revoked: string[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation(() => `blob:https://nightly.app.trygoat.ai/avatar-${++seq}`);
    vi.spyOn(URL, "revokeObjectURL").mockImplementation((url: string) => {
      revoked.push(url);
    });

    const fetched: string[] = [];
    let transportOpen = true;
    const penFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      fetched.push(url);
      return new Response(new Uint8Array([137, 80, 78, 71]), {
        status: 200,
        headers: { "Content-Type": "image/png" },
      });
    }) as unknown as typeof fetch;

    // Mimics real HostedPenTransport: one registered getter returning fetch only while state === "open".
    setHostedHttpSource(() => (transportOpen ? penFetch : null));

    // Synchronous URL helper fails closed on hosted web rather than emitting unreachable http://goat2.pen URLs.
    expect(resolveBotAvatarUrl(VALID_AVATAR)).toBeNull();
    expect(resolveBotAvatarUrl(VALID_AVATAR, "remote-mac")).toBeNull();

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <BotFaceDrawing
          shape="cat"
          color="sage"
          imageUrl={VALID_AVATAR}
          imageCrop="circle"
          main={false}
          size={48}
          place="header"
          state="idle"
          machineId="remote-mac"
        />,
      );
    });
    // The blob cache is its own module (hosted/hostedBlobCache.ts), loaded once the hosted source registers.
    await vi.waitFor(async () => {
      await act(async () => {
        await Promise.resolve();
      });
      expect(host.querySelector<HTMLImageElement>("img")?.getAttribute("src")).toBe(
        "blob:https://nightly.app.trygoat.ai/avatar-1",
      );
    });
    expect(fetched).toContain(`http://goat2.pen${VALID_AVATAR}?machine=remote-mac`);

    // Simulate real Pen disconnect (teardownActiveDial nulls http BEFORE calling clearHostedAssetBlobs).
    await act(async () => {
      transportOpen = false;
      clearHostedAssetBlobs();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(revoked).toContain("blob:https://nightly.app.trygoat.ai/avatar-1");
    expect(host.querySelector("img")).toBeNull();
    expect(host.querySelector("svg")).not.toBeNull();

    // Simulate real Pen reconnect (penWs open sets state="open" and calls notifyHostedHttpReady).
    await act(async () => {
      transportOpen = true;
      notifyHostedHttpReady();
    });
    await vi.waitFor(async () => {
      await act(async () => {
        await Promise.resolve();
      });
      expect(host.querySelector<HTMLImageElement>("img")?.getAttribute("src")).toBe(
        "blob:https://nightly.app.trygoat.ai/avatar-2",
      );
    });

    act(() => root.unmount());
    host.remove();
  });

  it("appends ?machine=<nodeId> on desktop/local web direct avatar URLs for remote bots", () => {
    setHostedHttpSource(null);
    expect(resolveBotAvatarUrl(VALID_AVATAR)).toBe(VALID_AVATAR);
    expect(resolveBotAvatarUrl(VALID_AVATAR, "peer-studio")).toBe(`${VALID_AVATAR}?machine=peer-studio`);
  });
});
