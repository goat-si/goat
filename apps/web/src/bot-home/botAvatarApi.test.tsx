// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { clearHostedAssetBlobs, setHostedHttpSource } from "../hosted/hostedHttp.ts";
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

describe("Hosted web custom bot avatars", () => {
  it("never puts http://goat2.pen directly into img src and tunnels /api/bots/avatars/* into a same-origin blob URL", async () => {
    let seq = 0;
    const revoked: string[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation(() => `blob:https://nightly.app.trygoat.ai/avatar-${++seq}`);
    vi.spyOn(URL, "revokeObjectURL").mockImplementation((url: string) => {
      revoked.push(url);
    });

    const fetched: string[] = [];
    const penFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      fetched.push(url);
      return new Response(new Uint8Array([137, 80, 78, 71]), {
        status: 200,
        headers: { "Content-Type": "image/png" },
      });
    }) as unknown as typeof fetch;

    setHostedHttpSource(() => penFetch);

    // Synchronous URL helper must fail closed on hosted web rather than emitting unreachable http://goat2.pen URLs.
    expect(resolveBotAvatarUrl(VALID_AVATAR)).toBeNull();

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
        />,
      );
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    const img = host.querySelector<HTMLImageElement>("img");
    expect(img).not.toBeNull();
    expect(img?.getAttribute("src")).toBe("blob:https://nightly.app.trygoat.ai/avatar-1");
    expect(img?.getAttribute("src")?.startsWith("http://goat2.pen")).toBe(false);
    expect(fetched).toContain(`http://goat2.pen${VALID_AVATAR}`);

    // Disconnecting hosted session revokes cached blobs and falls back cleanly to the vector face.
    await act(async () => {
      setHostedHttpSource(() => null);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(revoked).toContain("blob:https://nightly.app.trygoat.ai/avatar-1");
    expect(host.querySelector("img")).toBeNull();
    expect(host.querySelector("svg")).not.toBeNull();

    act(() => root.unmount());
    host.remove();
  });
});
