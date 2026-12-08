// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { resetLiveDeviceFramesForTests } from "./livePictureSource.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const flushMicrotasks = async () => {
  await Promise.resolve();
  await Promise.resolve();
};

let cleanup: (() => void) | undefined;

afterEach(() => {
  cleanup?.();
  cleanup = undefined;
  resetLiveDeviceFramesForTests();
  vi.useRealTimers();
  vi.restoreAllMocks();
  Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
});

async function mountCards(initialCards: readonly PreviewCard[], initialDockedHidden: boolean) {
  const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  fake.reconnect();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  let cards = initialCards;
  let dockedHidden = initialDockedHidden;
  const render = () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
        <PreviewSessionCards
          cards={cards}
          stopped={false}
          dockedHidden={dockedHidden}
          onStop={() => {}}
          onTakeOver={() => {}}
          onResume={() => {}}
        />
      </HostProvider>,
    );
  };
  await act(async () => {
    render();
    await flushMicrotasks();
  });
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
  };
  return {
    container,
    async rerender(next: { cards?: readonly PreviewCard[]; dockedHidden?: boolean }) {
      if (next.cards !== undefined) cards = next.cards;
      if (next.dockedHidden !== undefined) dockedHidden = next.dockedHidden;
      await act(async () => {
        render();
        await flushMicrotasks();
      });
    },
  };
}

describe("PreviewSessionCards dockedHidden polling gate", () => {
  it("suspends device /screenshot polling while dockedHidden is true and resumes when dockedHidden becomes false", async () => {
    vi.useFakeTimers();
    const prevFetch = globalThis.fetch;
    const prevHost = window.goat2Host;
    const prevCreateObjectUrl = URL.createObjectURL;
    const prevRevokeObjectUrl = URL.revokeObjectURL;
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "bearer" };
    let blobSeq = 0;
    URL.createObjectURL = vi.fn(() => `blob:device-frame-${++blobSeq}`);
    URL.revokeObjectURL = vi.fn();
    const screenshotUrls: string[] = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/screenshot")) screenshotUrls.push(url);
      return new Response(new Uint8Array([137, 80, 78, 71]), {
        status: 200,
        headers: { "content-type": "image/png" },
      });
    }) as typeof fetch;

    const deviceCard: PreviewCard = {
      id: "device-card-hidden-poll",
      threadId: "t-1",
      target: "iPhone 18 Pro",
      thread: "Mobile",
      status: "working",
      kind: "device",
      deviceId: "00008130-HIDE-POLL",
      deviceHostId: "local",
      devicePlatform: "ios",
      devicePhysical: true,
    };

    try {
      const { container, rerender } = await mountCards([deviceCard], true);
      await act(async () => {
        vi.advanceTimersByTime(4_500);
        await flushMicrotasks();
      });
      // Zero /screenshot requests while dockedHidden === true.
      expect(screenshotUrls).toHaveLength(0);
      expect(container.querySelector('img[data-device-live-frame="true"]')).toBeNull();

      // Unhide docked cards -> /screenshot polling starts immediately.
      await rerender({ dockedHidden: false });
      await act(async () => {
        await flushMicrotasks();
      });
      expect(screenshotUrls.length).toBeGreaterThanOrEqual(1);
      expect(screenshotUrls[0]).toContain("/api/device/physical-ios/00008130-HIDE-POLL/screenshot");
      expect(container.querySelector('img[data-device-live-frame="true"]')).not.toBeNull();

      // Re-hide docked cards -> polling stops and no further /screenshot requests fire.
      await rerender({ dockedHidden: true });
      const countAtHide = screenshotUrls.length;
      await act(async () => {
        vi.advanceTimersByTime(4_500);
        await flushMicrotasks();
      });
      expect(screenshotUrls).toHaveLength(countAtHide);
    } finally {
      globalThis.fetch = prevFetch;
      window.goat2Host = prevHost;
      URL.createObjectURL = prevCreateObjectUrl;
      URL.revokeObjectURL = prevRevokeObjectUrl;
    }
  });
});
