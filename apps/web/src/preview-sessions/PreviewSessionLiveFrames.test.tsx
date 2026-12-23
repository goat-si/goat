// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import type { PreviewFrameNoPicture } from "@goat2/contracts-rs";
import { PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { resetLiveDeviceFramesForTests } from "./livePictureSource.ts";
import { noteBrowserOwner } from "../browser/personHold.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const JPEG_1 = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const JPEG_2 = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";

const baseCard: PreviewCard = {
  id: "card-1",
  threadId: "t-1",
  target: "Notes",
  bundleId: "com.apple.Notes",
  thread: "Draft",
  status: "working",
  kind: "desktop",
  image: "https://example.test/stale-cell.png",
};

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

async function mountWithFakeHost(
  initialCards: readonly PreviewCard[] = [baseCard],
  initialStopped = false,
  initialDockedHidden = false,
) {
  const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  fake.reconnect();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  let cards = initialCards;
  let stopped = initialStopped;
  let dockedHidden = initialDockedHidden;
  const render = () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
        <PreviewSessionCards
          cards={cards}
          stopped={stopped}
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
    fake,
    client,
    container,
    async rerender(next: { cards?: readonly PreviewCard[]; stopped?: boolean; dockedHidden?: boolean }) {
      if (next.cards !== undefined) cards = next.cards;
      if (next.stopped !== undefined) stopped = next.stopped;
      if (next.dockedHidden !== undefined) dockedHidden = next.dockedHidden;
      await act(async () => {
        render();
        await flushMicrotasks();
      });
    },
  };
}

describe("PreviewSessionPicture live computer-use frames", () => {
  it("hides saved screenshots on stopped cards and pinned ended runs but shows keepLive fallback", async () => {
    const { container, rerender } = await mountWithFakeHost([{ ...baseCard, id: "fallback-stop", status: "stopped" }]);
    expect(container.querySelector("img")).toBeNull();
    await rerender({ cards: [{ ...baseCard, id: "fallback-stop", status: "stopped", keepLive: true }] });
    expect(container.querySelector("img")).not.toBeNull();
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());
    await rerender({ cards: [] });
    expect(container.querySelector("img")).toBeNull();
  });

  it("does not resubscribe after host stop on remount until a new run", async () => {
    const card = { ...baseCard, id: "remount-stop", runId: "run-old" };
    const { fake, container, rerender } = await mountWithFakeHost([card]);
    await act(async () => { fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "stopped" }); await flushMicrotasks(); });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    await rerender({ cards: [] });
    await rerender({ cards: [card] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();
    await rerender({ cards: [{ ...card, runId: "run-new" }] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
  });
  it("unsubscribes a pinned keepLive card when its run ends", async () => {
    const { fake, container, rerender } = await mountWithFakeHost([{ ...baseCard, keepLive: true }]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());
    await rerender({ cards: [] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
  });

  it("wipes and unsubscribes when the host reports stopped", async () => {
    const { fake, container } = await mountWithFakeHost([{ ...baseCard, id: "host-stop-only", keepLive: true }]);
    await act(async () => { fake.emitPreviewFrame("t-1", { type: "frame", seq: 1, width: 320, height: 200, mime: "image/jpeg", data: JPEG_1 }); await flushMicrotasks(); });
    await act(async () => { fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "stopped" }); await flushMicrotasks(); });
    expect(container.querySelector("img")).toBeNull();
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
  });

  it.each(["desktop", "browser"] as const)("wipes %s fallback images on explicit stop and document hide", async (kind) => {
    const picture: PreviewCard = { ...baseCard, id: `fallback-${kind}`, kind, image: "https://example.test/frame.png" };
    const { container, rerender } = await mountWithFakeHost([picture]);
    expect(container.querySelector("img")).not.toBeNull();
    await rerender({ stopped: true });
    expect(container.querySelector("img")).toBeNull();
    await rerender({ stopped: false });
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); await flushMicrotasks(); });
    expect(container.querySelector("img")).toBeNull();
  });
  it("wipes a completed card without keepLive and does not subscribe", async () => {
    const { fake, container, rerender } = await mountWithFakeHost([{ ...baseCard, image: undefined as unknown as string }]);
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "frame", seq: 1, width: 320, height: 200, mime: "image/jpeg", data: JPEG_1 });
      await flushMicrotasks();
    });
    await rerender({ cards: [{ ...baseCard, image: undefined as unknown as string, status: "stopped" }] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
  });
  it("retains the live frame across a transient unavailable event", async () => {
    const { fake, container } = await mountWithFakeHost();
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "frame", seq: 1, width: 320, height: 200, mime: "image/jpeg", data: JPEG_1 });
      await flushMicrotasks();
    });
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "windowUnknown" });
      await flushMicrotasks();
    });
    expect(container.querySelector('img[data-live-frame="true"]')?.getAttribute("src")).toBe(`data:image/jpeg;base64,${JPEG_1}`);
  });
  it("keeps a completed cell live during its active run and wipes on capture refusal", async () => {
    const { fake, container, rerender } = await mountWithFakeHost();
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "frame", seq: 1, width: 320, height: 200, mime: "image/jpeg", data: JPEG_1 });
      await flushMicrotasks();
    });
    await rerender({ cards: [{ ...baseCard, status: "stopped", keepLive: true } as PreviewCard] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    expect(container.querySelector('img[data-live-frame="true"]')).not.toBeNull();
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "appNotApproved" });
      await flushMicrotasks();
    });
    expect(container.querySelector("img")).toBeNull();
  });

  it("subscribes at v1 cadence (480px/500ms), renders updating JPEGs without mutating HostSnapshot, and unsubscribes cleanly", async () => {
    const { fake, client, container } = await mountWithFakeHost();
    const subs = fake.getPreviewFrameSubscriptions();
    expect(subs).toHaveLength(1);
    expect(subs[0]).toMatchObject({ threadId: "t-1", bundleId: "com.apple.Notes", target: "Notes" });
    const sent = fake.received.find((frame) => frame.type === "subscribe_preview_frames");
    expect(sent).toMatchObject({
      type: "subscribe_preview_frames",
      threadId: "t-1",
      bundleId: "com.apple.Notes",
      target: "Notes",
      maxWidth: 480,
      frameIntervalMs: 500,
    });

    const snapBefore = client.getSnapshot();
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        capturedAt: Date.now(),
        ageMs: 10,
      });
      await flushMicrotasks();
    });
    // Live frame delivery must NOT trigger global HostSnapshot churn.
    expect(client.getSnapshot()).toBe(snapBefore);
    const img1 = container.querySelector<HTMLImageElement>('img[data-live-frame="true"]');
    expect(img1?.getAttribute("src")).toBe(`data:image/jpeg;base64,${JPEG_1}`);

    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 2,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_2,
        capturedAt: Date.now(),
        ageMs: 8,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src")).toBe(
      `data:image/jpeg;base64,${JPEG_2}`,
    );

    cleanup?.();
    cleanup = undefined;
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
  });

  it("wipes live and fallback pictures immediately on private and shows v1 Screen Recording / refusal copy", async () => {
    const { fake, container } = await mountWithFakeHost();
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector("img")).not.toBeNull();

    // Secure field focused -> Private lock, zero pixels (neither live nor stale screen-cell fallback).
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "private" });
      await flushMicrotasks();
    });
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    // Screen Recording grant missing -> exact v1 prompt guidance, zero pixels.
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "screenRecordingNotGranted" });
      await flushMicrotasks();
    });
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Allow Screen Recording for GOAT Computer Use");

    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "appNotApproved" });
      await flushMicrotasks();
    });
    expect(container.textContent).toContain("This app is not approved for the agent");
  });

  it("pauses subscription on hidden document, wipes on stop, and marks stale after 3s", async () => {
    vi.useFakeTimers();
    const { fake, container, rerender } = await mountWithFakeHost();
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        ageMs: 12,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();

    // 3s without another frame -> v1 "Picture not updating" badge.
    await act(async () => {
      vi.advanceTimersByTime(3_000);
      await flushMicrotasks();
    });
    expect(container.querySelector('[data-live-frame-stale="true"]')?.textContent).toContain("Picture not updating");

    // Fresh frame clears stale badge.
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 2,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_2,
        ageMs: 5,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();

    // Stopping while visible unsubscribes and wipes retained pixels.
    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();

    // Resuming and receiving a fresh frame, then hiding clears the retained JPEG so stopping before
    // a new frame arrives never resurrects pre-hide pixels.
    await rerender({ stopped: false });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 3,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        ageMs: 4,
      });
      await flushMicrotasks();
    });

    // Backgrounded document unsubscribes immediately and wipes retained pixels.
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await flushMicrotasks();
    });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);

    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await flushMicrotasks();
    });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);

    // Stopping before any post-hide frame arrives must NOT resurrect JPEG_1.
    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
  });

  it("resubscribes on reconnect and falls back gracefully if an older host sends untagged bad_frame", async () => {
    const { fake, container } = await mountWithFakeHost([{ ...baseCard, image: undefined as unknown as string }]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);

    await act(async () => {
      fake.drop();
      fake.reconnect();
      await flushMicrotasks();
    });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    await act(async () => {
      // Exact untagged error shape sent by ws/mod.rs bad_frame_message on older hosts.
      (fake as unknown as { emit: (frame: unknown) => void }).emit({ type: "error", code: "bad_frame", message: "not a valid subscribe_preview_frames frame" });
      await flushMicrotasks();
    });
    expect(container.textContent).toContain("This computer cannot show a picture");
  });

  it("renders v1 exact copy for all 8 non-private PreviewFrameNoPicture reasons", async () => {
    const { fake, container } = await mountWithFakeHost([{ ...baseCard, id: "reason-copy-card", image: undefined as unknown as string }]);
    const expected: ReadonlyArray<readonly [Exclude<PreviewFrameNoPicture, "private">, string]> = [
      ["screenRecordingNotGranted", "Allow Screen Recording for GOAT Computer Use"],
      ["appNotApproved", "This app is not approved for the agent"],
      ["windowGone", "The window is closed"],
      ["windowUnknown", "Waiting for the agent's window"],
      ["paused", "Paused"],
      ["unsupported", "This computer cannot show a picture"],
      ["captureFailed", "Could not capture the window"],
      ["stopped", "Stopped"],
    ];

    for (const [reason, copy] of expected) {
      await act(async () => {
        fake.emitPreviewFrame("t-1", { type: "unavailable", reason });
        await flushMicrotasks();
      });
      expect(container.querySelector("img")).toBeNull();
      expect(container.textContent).toContain(copy);
    }
  });

  it("shows the stale badge immediately when frame.ageMs > 3000, clears on fresh frame, and hides when stopped or hidden", async () => {
    vi.useFakeTimers();
    const { fake, container, rerender } = await mountWithFakeHost();

    // Frame already older than 3s when delivered -> stale badge shows immediately without waiting for timer.
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 400,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        ageMs: 3_001,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector('[data-live-frame-stale="true"]')?.textContent).toContain("Picture not updating");
    const fitted = container.querySelector<HTMLDivElement>('[data-fitted-screen="true"]');
    expect(fitted?.style.aspectRatio).toBe("2 / 1");

    // Stopping hides the stale badge and wipes the retained live frame.
    await rerender({ stopped: true });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();
    expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')).toBeNull();

    // Resuming and delivering a fresh frame (ageMs <= 3000) keeps the stale badge cleared.
    await rerender({ stopped: false });
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 2,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_2,
        ageMs: 3_000,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();

    // Another stale frame -> immediately badged, then hiding the document clears the badge and unsubscribes.
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 3,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        ageMs: 4_500,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector('[data-live-frame-stale="true"]')?.textContent).toContain("Picture not updating");

    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await flushMicrotasks();
    });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
  });

  it("never leaks fallback card.image or dimmed last live frame when private is followed by stopped or hidden", async () => {
    const { fake, container, rerender } = await mountWithFakeHost();
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        ageMs: 10,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src")).toBe(
      `data:image/jpeg;base64,${JPEG_1}`,
    );

    // Private lock wipes live frame and suppresses fallback card.image immediately.
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "private" });
      await flushMicrotasks();
    });
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    // Transitioning to stopped (both via host-wide stopped prop and card.status === "stopped") must STILL render zero images.
    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    await rerender({ cards: [{ ...baseCard, status: "stopped" }], stopped: false });
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    // Returning to active + hidden document before any non-private frame also never leaks card.image.
    await rerender({ cards: [baseCard], stopped: false });
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await flushMicrotasks();
    });
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    // A fresh non-private frame after foregrounding lifts the private lock.
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await flushMicrotasks();
    });
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 2,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_2,
        ageMs: 5,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src")).toBe(
      `data:image/jpeg;base64,${JPEG_2}`,
    );
  });

  it("resets live event, stale timer, lastLive, and private lock cleanly when card.id changes on the same mounted PreviewSessionPicture", async () => {
    vi.useFakeTimers();
    const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 5 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    fake.reconnect();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const renderPicture = (card: PreviewCard, stopped = false) => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionPicture card={card} stopped={stopped} />
        </HostProvider>,
      );
    };
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
    };

    const card1: PreviewCard = { ...baseCard, id: "card-1", image: undefined as unknown as string };
    // Card 2 shares the same threadId/bundleId/target (e.g. a new run of the same app) with a different card.id.
    const card2: PreviewCard = { ...baseCard, id: "card-2", image: undefined as unknown as string };

    await act(async () => {
      renderPicture(card1);
      await flushMicrotasks();
    });
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        ageMs: 10,
      });
      await flushMicrotasks();
    });
    await act(async () => {
      vi.advanceTimersByTime(3_000);
      await flushMicrotasks();
    });
    expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src")).toBe(
      `data:image/jpeg;base64,${JPEG_1}`,
    );
    expect(container.querySelector('[data-live-frame-stale="true"]')).not.toBeNull();

    // Switching card.id resets live frame and stale badge immediately so card-1 never flashes on card-2.
    await act(async () => {
      renderPicture(card2);
      await flushMicrotasks();
    });
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();
    expect(container.textContent).toContain("No preview");

    // Stopping card-2 before it receives its own frame must not show card-1's lastLive either.
    await act(async () => {
      renderPicture(card2, true);
      await flushMicrotasks();
    });
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
  });

  it("shows a browser screenshot when ownership is unknown", async () => {
    // The host reports an agent-owned tab for this thread.
    const targetId = JSON.stringify(["goat2-local", "t-browser", null, "tab-1"]);
    noteBrowserOwner({ type: "browser_tab_owner", subId: "s", threadId: "t-browser", tabId: targetId, generation: 1, sequence: 1, owner: "agent" });
    noteBrowserOwner({ type: "browser_tab_owners_caught_up", subId: "s", threadId: "t-browser" });
    const browserCard: PreviewCard = {
      id: "browser-card-1",
      threadId: "t-browser",
      target: "example.test",
      tabId: "tab-1",
      thread: "Browse",
      status: "working",
      kind: "browser",
      image: "https://example.test/tab.png",
    };
    const { fake, container } = await mountWithFakeHost([browserCard]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    expect(fake.received.filter((frame) => frame.type === "subscribe_preview_frames")).toHaveLength(1);
    expect(container.querySelector('[data-browser-card-mask="unknown"]')).toBeNull();
    expect(container.querySelector("img")?.getAttribute("src")).toBe(browserCard.image);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
  });

  it("shows a browser screenshot when a person controls another tab", async () => {
    const threadId = "person-visible-thread";
    const tabId = JSON.stringify(["goat2-local", threadId, null, "human-tab"]);
    noteBrowserOwner({ type: "browser_tab_owner", subId: "s", threadId, tabId, generation: 1, sequence: 1, owner: "person" });
    noteBrowserOwner({ type: "browser_tab_owners_caught_up", subId: "s", threadId });
    const browser: PreviewCard = { id: "person-visible-card", threadId, target: "example.test", thread: "Browse", status: "working", kind: "browser", image: "https://example.test/person.png" };
    const { container } = await mountWithFakeHost([browser]);
    expect(container.querySelector('[data-browser-card-mask]')).toBeNull();
    expect(container.querySelector("img")?.getAttribute("src")).toBe(browser.image);
  });

  it("preserves the Private lock wipe across unmount and remount when the card is stopped", async () => {
    const privateCard: PreviewCard = {
      ...baseCard,
      id: "card-private-remount",
      image: "https://example.test/stale-cell.png",
    };
    const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 5 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    fake.reconnect();
    const container = document.createElement("div");
    document.body.append(container);
    let root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
    };

    const renderStopped = (stopped: boolean) => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionPicture card={privateCard} stopped={stopped} />
        </HostProvider>,
      );
    };

    await act(async () => {
      renderStopped(false);
      await flushMicrotasks();
    });
    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "private" });
      await flushMicrotasks();
    });
    expect(container.textContent).toContain("Private");
    expect(container.querySelector("img")).toBeNull();

    // Unmount (e.g. PreviewSessionStack hides when right panel opens), then remount stopped.
    await act(async () => {
      root.unmount();
      await flushMicrotasks();
    });
    root = createRoot(container);
    await act(async () => {
      renderStopped(true);
      await flushMicrotasks();
    });

    // Stopped card does not subscribe, yet MUST NOT leak the stale fallback image after Private.
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");
  });

  it("drops the retained picture when its preview stream fails (a remote thread's machine lost), also batched with a wipe, so a stopped card shows no old pixels", async () => {
    for (const batched of [false, true]) {
      const card: PreviewCard = { ...baseCard, id: `card-stream-failed-${batched}`, image: "https://example.test/pre-failure.png" };
      const { fake, container, rerender } = await mountWithFakeHost([card]);
      await act(async () => {
        fake.emitPreviewFrame("t-1", { type: "frame", seq: 1, width: 320, height: 200, mime: "image/jpeg", data: JPEG_1, ageMs: 5 });
        await flushMicrotasks();
      });
      expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src")).toBe(
        `data:image/jpeg;base64,${JPEG_1}`,
      );
      const [sub] = fake.getPreviewFrameSubscriptions();
      if (!sub) throw new Error("expected a preview subscription");
      await act(async () => {
        if (batched) (fake as unknown as { emit: (frame: unknown) => void }).emit({ type: "preview_frame", subId: sub.subId, threadId: "t-1", event: { type: "unavailable", reason: "private" } });
        (fake as unknown as { emit: (frame: unknown) => void }).emit({ type: "error", subId: sub.subId, code: "remote_unreachable", message: "jun's MacBook Pro is offline or unreachable" });
        await flushMicrotasks();
      });
      expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
      await rerender({ stopped: true });
      expect(container.querySelector("img")).toBeNull();
      cleanup?.();
      cleanup = undefined;
    }
  });

  it("wipes lastLive and cached live frame on WS disconnect/teardown so stopped or reconnected card never shows pre-disconnect image", async () => {
    const cardWithFallback: PreviewCard = {
      ...baseCard,
      id: "card-disconnect-wipe",
      image: "https://example.test/pre-private-fallback.png",
    };
    const { fake, container, rerender } = await mountWithFakeHost([cardWithFallback]);

    // Card displays a live JPEG before an undelivered Private + stalled replacement + Stop tears down the WS.
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        ageMs: 5,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src")).toBe(
      `data:image/jpeg;base64,${JPEG_1}`,
    );

    // Host aborts stalled replacement JPEG on Stop and tears down the WS before any Private frame arrives.
    await act(async () => {
      fake.drop();
      await flushMicrotasks();
    });
    expect(container.querySelector("img")).toBeNull();

    // Even after WS reconnects (before any fresh frame arrives), pre-disconnect image MUST NOT reappear.
    await act(async () => {
      fake.reconnect();
      await flushMicrotasks();
    });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    expect(container.querySelector("img")).toBeNull();

    // And when the card becomes stopped, it shows the stopped placeholder — NEVER the pre-disconnect JPEG or fallback.
    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();

    // Also cover same-tick disconnect + reconnect + stopped transition on a fresh card.
    const batchedCard: PreviewCard = {
      ...baseCard,
      id: "card-disconnect-batched",
      image: "https://example.test/pre-private-batched.png",
    };
    await rerender({ cards: [batchedCard], stopped: false });
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 2,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_2,
        ageMs: 5,
      });
      await flushMicrotasks();
    });
    expect(container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src")).toBe(
      `data:image/jpeg;base64,${JPEG_2}`,
    );
    await act(async () => {
      fake.drop();
      fake.reconnect();
      await flushMicrotasks();
    });
    await rerender({ cards: [batchedCard], stopped: true });
    expect(container.querySelector("img")).toBeNull();
  });

  it("renders paired live frames and cursors simultaneously across multiple desktop cards on the same thread (DF-505)", async () => {
    const card1: PreviewCard = {
      id: "card-notes",
      threadId: "t-1",
      runId: "run-1",
      target: "Notes",
      bundleId: "com.apple.Notes",
      thread: "Multi",
      status: "working",
      kind: "desktop",
    };
    const card2: PreviewCard = {
      id: "card-calc",
      threadId: "t-1",
      runId: "run-1",
      target: "Calculator",
      bundleId: "com.apple.calculator",
      thread: "Multi",
      status: "working",
      kind: "desktop",
    };
    const { fake, container } = await mountWithFakeHost([card1, card2]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(2);

    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        capturedAt: Date.now(),
        ageMs: 5,
        windowId: 101,
        cursorState: {
          identity: {
            environmentId: "t-1",
            runId: "run-1",
            turnId: "turn-1",
            targetId: "window:101",
            generation: 1,
            sequence: 1,
          },
          phase: "acting",
          point: { fx: 0.4, fy: 0.4 },
          label: "Agent",
        },
      });
      await flushMicrotasks();
    });

    // Both cards on the same thread render live frames and mount their paired cursor layer (single-card cap removed).
    expect(container.querySelectorAll('img[data-live-frame="true"]')).toHaveLength(2);
    expect(container.querySelectorAll('[data-app-picture-agent-cursor]')).toHaveLength(2);
  });

  it("never subscribes a stopped browser card without tabId to unscoped live_frame even if keepLive is true, and wipes retained pixels on transition", async () => {
    const activeUnscopedCard: PreviewCard = {
      id: "ghost-kakao-stopped",
      threadId: "t-1",
      runId: "run-1",
      target: "kakao.com",
      thread: "Browse",
      status: "working",
      keepLive: true,
      kind: "browser",
      image: "data:image/png;base64,iVBORw0KGgo=",
    };
    const { fake, container, rerender } = await mountWithFakeHost([activeUnscopedCard]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: "/9j/4AAQSkZJRg==",
        capturedAt: Date.now(),
      });
      await flushMicrotasks();
    });
    expect(container.querySelectorAll('img[data-live-frame="true"]')).toHaveLength(1);

    // P1-3: Transitioning to stopped (even with keepLive: true) must unsubscribe AND wipe retained live & fallback pixels.
    await rerender({ cards: [{ ...activeUnscopedCard, status: "stopped", keepLive: true }] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelectorAll("img")).toHaveLength(0);
  });

  it("UI-P2: retains dimmed last frame and auto-dismisses unpinned stopped desktop cards 1.5s after windowGone, while keeping pinned cards with App closed", async () => {
    vi.useFakeTimers();
    const calcCard: PreviewCard = {
      id: "calc-quit-unpinned",
      threadId: "t-1",
      runId: "run-1",
      target: "Calculator",
      bundleId: "com.apple.calculator",
      thread: "Math",
      status: "stopped",
      keepLive: true,
      kind: "desktop",
    };
    const pinnedCard: PreviewCard = {
      id: "textedit-quit-pinned",
      threadId: "t-1",
      runId: "run-1",
      target: "TextEdit",
      bundleId: "com.apple.TextEdit",
      thread: "Draft",
      status: "stopped",
      keepLive: true,
      kind: "desktop",
    };
    const { fake, container } = await mountWithFakeHost([calcCard, pinnedCard]);
    // Pin TextEdit card before quit
    const pinButtons = container.querySelectorAll<HTMLButtonElement>('[aria-label="Pin"]');
    expect(pinButtons).toHaveLength(2);
    await act(async () => {
      pinButtons[1]!.click();
    });

    // Emit live frame for both, then windowGone (app quit)
    await act(async () => {
      fake.emitPreviewFrame("t-1", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: JPEG_1,
        capturedAt: Date.now(),
      });
      await flushMicrotasks();
    });
    expect(container.querySelectorAll('img[data-live-frame="true"]')).toHaveLength(2);

    await act(async () => {
      fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "windowGone" });
      await flushMicrotasks();
    });

    // Immediately after windowGone: unpinned card keeps dimmed last frame and marks auto-dismissing
    const articlesBefore = container.querySelectorAll("article");
    expect(articlesBefore).toHaveLength(2);
    expect(articlesBefore[0]!.getAttribute("data-auto-dismissing")).toBe("true");
    expect(articlesBefore[0]!.querySelector('img[data-live-frame="true"]')?.className).toContain("opacity-50");
    // Pinned card shows clear "App closed" label and is NOT auto-dismissing
    expect(articlesBefore[1]!.getAttribute("data-auto-dismissing")).not.toBe("true");
    expect(articlesBefore[1]!.textContent).toContain("App closed");

    // Still visible at 1400ms
    await act(async () => {
      vi.advanceTimersByTime(1_400);
      await flushMicrotasks();
    });
    expect(container.querySelectorAll("article")).toHaveLength(2);

    // At 1500ms: unpinned Calculator card auto-dismisses cleanly; pinned TextEdit stays with "App closed"
    await act(async () => {
      vi.advanceTimersByTime(150);
      await flushMicrotasks();
    });
    const remaining = container.querySelectorAll("article");
    expect(remaining).toHaveLength(1);
    expect(remaining[0]!.textContent).toContain("TextEdit");
    expect(remaining[0]!.textContent).toContain("App closed");
  });

  it("fades an unpinned browser card 1.5s after its tab is gone, not between two live steps", async () => {
    vi.useFakeTimers();
    const tab: PreviewCard = { id: "tab-gone", threadId: "t-1", runId: "run-1", target: "example.test", tabId: "tab-1", thread: "Draft", status: "stopped", keepLive: true, kind: "browser" };
    const { fake, container } = await mountWithFakeHost([tab]);
    const emit = (event: Parameters<FakeHost["emitPreviewFrame"]>[1]) => act(async () => { fake.emitPreviewFrame("t-1", event); await flushMicrotasks(); });
    const pass = (ms: number) => act(async () => { vi.advanceTimersByTime(ms); await flushMicrotasks(); });
    // Between two steps the finished card keeps its live page and stays.
    await emit({ type: "frame", seq: 1, width: 320, height: 200, mime: "image/jpeg", data: JPEG_1, capturedAt: Date.now() });
    await pass(2_000);
    expect(container.querySelectorAll("article")).toHaveLength(1);

    await emit({ type: "unavailable", reason: "windowGone" });
    expect(container.querySelector("article")?.getAttribute("data-auto-dismissing")).toBe("true");
    await pass(1_400);
    expect(container.querySelectorAll("article")).toHaveLength(1);
    await pass(150);
    expect(container.querySelectorAll("article")).toHaveLength(0);
  });

  it("keeps a pinned browser card whose tab is gone", async () => {
    vi.useFakeTimers();
    const tab: PreviewCard = { id: "tab-pinned", threadId: "t-1", runId: "run-1", target: "example.test", tabId: "tab-1", thread: "Draft", status: "stopped", keepLive: true, kind: "browser" };
    const { fake, container } = await mountWithFakeHost([tab]);
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
    await act(async () => { fake.emitPreviewFrame("t-1", { type: "unavailable", reason: "windowGone" }); await flushMicrotasks(); });
    await act(async () => { vi.advanceTimersByTime(5_000); await flushMicrotasks(); });
    expect(container.querySelectorAll("article")).toHaveLength(1);
  });
});
