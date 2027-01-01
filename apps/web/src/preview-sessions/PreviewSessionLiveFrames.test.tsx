// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio integration tests covering PreviewSessionPicture.tsx, browserPictureFrame.tsx, PreviewSessionStack.tsx, and extensionTabs.ts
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
import { noteExplicitBrowserTakeover, reloadPersonHoldsForTests } from "../browser/personHold.ts";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { resetLiveDeviceFramesForTests } from "./livePictureSource.ts";
import { noteBrowserOwner } from "../browser/personHold.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
HTMLImageElement.prototype.decode = async () => {};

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

const flushMicrotasks = async () => { await Promise.resolve(); await Promise.resolve(); };
const liveSrc = (container: HTMLElement) => container.querySelector<HTMLImageElement>('img[data-live-frame="true"]')?.getAttribute("src");
const emitFrame = (fake: FakeHost, seq: number, data = JPEG_1, extra: Record<string, unknown> = {}, threadId = "t-1") =>
  act(async () => {
    fake.emitPreviewFrame(threadId, { type: "frame", seq, width: 320, height: 200, mime: "image/jpeg", data, ...extra } as Parameters<FakeHost["emitPreviewFrame"]>[1]);
    await flushMicrotasks();
  });
const emitUnavailable = (fake: FakeHost, reason: PreviewFrameNoPicture, threadId = "t-1") =>
  act(async () => {
    fake.emitPreviewFrame(threadId, { type: "unavailable", reason });
    await flushMicrotasks();
  });
const emitRaw = (fake: FakeHost, raw: unknown) =>
  act(async () => {
    (fake as unknown as { emit: (frame: unknown) => void }).emit(raw);
    await flushMicrotasks();
  });
const setVisibility = (value: "visible" | "hidden") => {
  Object.defineProperty(document, "visibilityState", { value, configurable: true });
  return act(async () => { document.dispatchEvent(new Event("visibilitychange")); await flushMicrotasks(); });
};
const advance = (ms: number) => act(async () => { vi.advanceTimersByTime(ms); await flushMicrotasks(); });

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
        <PreviewSessionCards cards={cards} stopped={stopped} dockedHidden={dockedHidden} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />
      </HostProvider>,
    );
  };
  await act(async () => { render(); await flushMicrotasks(); });
  cleanup = () => { act(() => root.unmount()); client.close(); container.remove(); };
  return {
    fake,
    client,
    container,
    async rerender(next: { cards?: readonly PreviewCard[]; stopped?: boolean; dockedHidden?: boolean }) {
      if (next.cards !== undefined) cards = next.cards;
      if (next.stopped !== undefined) stopped = next.stopped;
      if (next.dockedHidden !== undefined) dockedHidden = next.dockedHidden;
      await act(async () => { render(); await flushMicrotasks(); });
    },
  };
}

async function mountPicture(initialCard: PreviewCard, initialStopped = false) {
  const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  fake.reconnect();
  const container = document.createElement("div");
  document.body.append(container);
  let root = createRoot(container);
  const render = (card: PreviewCard, stopped = false) =>
    act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionPicture card={card} stopped={stopped} />
        </HostProvider>,
      );
      await flushMicrotasks();
    });
  cleanup = () => { act(() => root.unmount()); client.close(); container.remove(); };
  await render(initialCard, initialStopped);
  return {
    fake,
    container,
    render,
    async remount(card: PreviewCard, stopped: boolean) {
      await act(async () => { root.unmount(); await flushMicrotasks(); });
      root = createRoot(container);
      await render(card, stopped);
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
    await emitUnavailable(fake, "stopped");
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
    await emitFrame(fake, 1);
    await emitUnavailable(fake, "stopped");
    expect(container.querySelector("img")).toBeNull();
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
  });

  it.each(["desktop", "browser"] as const)("wipes %s fallback images on explicit stop and document hide", async (kind) => {
    const { container, rerender } = await mountWithFakeHost([{ ...baseCard, id: `fallback-${kind}`, kind, image: "https://example.test/frame.png" }]);
    expect(container.querySelector("img")).not.toBeNull();
    await rerender({ stopped: true });
    expect(container.querySelector("img")).toBeNull();
    await rerender({ stopped: false });
    await setVisibility("hidden");
    expect(container.querySelector("img")).toBeNull();
  });

  it("wipes a completed card without keepLive and does not subscribe", async () => {
    const { fake, container, rerender } = await mountWithFakeHost([{ ...baseCard, image: undefined as unknown as string }]);
    await emitFrame(fake, 1);
    await rerender({ cards: [{ ...baseCard, image: undefined as unknown as string, status: "stopped" }] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
  });

  it("retains the live frame across a transient unavailable event", async () => {
    const { fake, container } = await mountWithFakeHost();
    await emitFrame(fake, 1);
    await emitUnavailable(fake, "windowUnknown");
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);
  });

  it("keeps a completed cell live during its active run and wipes on capture refusal", async () => {
    const { fake, container, rerender } = await mountWithFakeHost();
    await emitFrame(fake, 1);
    await rerender({ cards: [{ ...baseCard, status: "stopped", keepLive: true } as PreviewCard] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    expect(container.querySelector('img[data-live-frame="true"]')).not.toBeNull();
    await emitUnavailable(fake, "appNotApproved");
    expect(container.querySelector("img")).toBeNull();
  });

  it("subscribes at v1 cadence (480px/500ms), renders updating JPEGs without mutating HostSnapshot, and unsubscribes cleanly", async () => {
    const { fake, client, container } = await mountWithFakeHost();
    const subs = fake.getPreviewFrameSubscriptions();
    expect(subs).toHaveLength(1);
    expect(subs[0]).toMatchObject({ threadId: "t-1", bundleId: "com.apple.Notes", target: "Notes" });
    expect(fake.received.find((frame) => frame.type === "subscribe_preview_frames")).toMatchObject({
      type: "subscribe_preview_frames",
      threadId: "t-1",
      bundleId: "com.apple.Notes",
      target: "Notes",
      maxWidth: 480,
      frameIntervalMs: 500,
    });

    const snapBefore = client.getSnapshot();
    await emitFrame(fake, 1, JPEG_1, { capturedAt: Date.now(), ageMs: 10 });
    expect(client.getSnapshot()).toBe(snapBefore);
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);

    await emitFrame(fake, 2, JPEG_2, { capturedAt: Date.now(), ageMs: 8 });
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_2}`);

    cleanup?.();
    cleanup = undefined;
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
  });

  it("wipes live and fallback pictures immediately on private and shows v1 Screen Recording / refusal copy", async () => {
    const { fake, container } = await mountWithFakeHost();
    await emitFrame(fake, 1);
    expect(container.querySelector("img")).not.toBeNull();

    await emitUnavailable(fake, "private");
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    await emitUnavailable(fake, "screenRecordingNotGranted");
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Allow Screen Recording for GOAT Computer Use");

    await emitUnavailable(fake, "appNotApproved");
    expect(container.textContent).toContain("This app is not approved for the agent");
  });

  it("pauses subscription on hidden document, wipes on stop, and marks stale after 3s", async () => {
    vi.useFakeTimers();
    const { fake, container, rerender } = await mountWithFakeHost();
    await emitFrame(fake, 1, JPEG_1, { ageMs: 12 });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();

    await advance(3_000);
    expect(container.querySelector('[data-live-frame-stale="true"]')?.textContent).toContain("Picture not updating");

    await emitFrame(fake, 2, JPEG_2, { ageMs: 5 });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();

    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();

    await rerender({ stopped: false });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    await emitFrame(fake, 3, JPEG_1, { ageMs: 4 });

    await setVisibility("hidden");
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    await setVisibility("visible");
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);

    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
  });

  it("resubscribes on reconnect and falls back gracefully if an older host sends untagged bad_frame", async () => {
    const { fake, container } = await mountWithFakeHost([{ ...baseCard, image: undefined as unknown as string }]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    await act(async () => { fake.drop(); fake.reconnect(); await flushMicrotasks(); });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    await emitRaw(fake, { type: "error", code: "bad_frame", message: "not a valid subscribe_preview_frames frame" });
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
      await emitUnavailable(fake, reason);
      expect(container.querySelector("img")).toBeNull();
      expect(container.textContent).toContain(copy);
    }
  });

  it("shows the stale badge immediately when frame.ageMs > 3000, clears on fresh frame, and hides when stopped or hidden", async () => {
    vi.useFakeTimers();
    const { fake, container, rerender } = await mountWithFakeHost();
    await emitFrame(fake, 1, JPEG_1, { width: 400, height: 200, ageMs: 3_001 });
    expect(container.querySelector('[data-live-frame-stale="true"]')?.textContent).toContain("Picture not updating");
    expect(container.querySelector<HTMLDivElement>('[data-fitted-screen="true"]')?.style.aspectRatio).toBe("2 / 1");

    await rerender({ stopped: true });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();

    await rerender({ stopped: false });
    await emitFrame(fake, 2, JPEG_2, { ageMs: 3_000 });
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();

    await emitFrame(fake, 3, JPEG_1, { ageMs: 4_500 });
    expect(container.querySelector('[data-live-frame-stale="true"]')?.textContent).toContain("Picture not updating");

    await setVisibility("hidden");
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
  });

  it("never leaks fallback card.image or dimmed last live frame when private is followed by stopped or hidden", async () => {
    const { fake, container, rerender } = await mountWithFakeHost();
    await emitFrame(fake, 1, JPEG_1, { ageMs: 10 });
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);

    await emitUnavailable(fake, "private");
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    await rerender({ cards: [{ ...baseCard, status: "stopped" }], stopped: false });
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    await rerender({ cards: [baseCard], stopped: false });
    await setVisibility("hidden");
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");

    await setVisibility("visible");
    await emitFrame(fake, 2, JPEG_2, { ageMs: 5 });
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_2}`);
  });

  it("resets live event, stale timer, lastLive, and private lock cleanly when card.id changes on the same mounted PreviewSessionPicture", async () => {
    vi.useFakeTimers();
    const card1: PreviewCard = { ...baseCard, id: "card-1", image: undefined as unknown as string };
    const card2: PreviewCard = { ...baseCard, id: "card-2", image: undefined as unknown as string };
    const { fake, container, render } = await mountPicture(card1);

    await emitFrame(fake, 1, JPEG_1, { ageMs: 10 });
    await advance(3_000);
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);
    expect(container.querySelector('[data-live-frame-stale="true"]')).not.toBeNull();

    await render(card2);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
    expect(container.querySelector('[data-live-frame-stale="true"]')).toBeNull();
    expect(container.textContent).toContain("No preview");

    await render(card2, true);
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
  });

  it("shows a browser screenshot when ownership is unknown", async () => {
    const targetId = JSON.stringify(["goat2-local", "t-browser", null, "tab-1"]);
    noteBrowserOwner({ type: "browser_tab_owner", subId: "s", threadId: "t-browser", tabId: targetId, generation: 1, sequence: 1, owner: "agent" });
    noteBrowserOwner({ type: "browser_tab_owners_caught_up", subId: "s", threadId: "t-browser" });
    const browserCard: PreviewCard = { id: "browser-card-1", threadId: "t-browser", target: "example.test", tabId: "tab-1", thread: "Browse", status: "working", kind: "browser", image: "https://example.test/tab.png" };
    const { fake, container } = await mountWithFakeHost([browserCard]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    const subscriptions = fake.received.filter((frame) => frame.type === "subscribe_preview_frames");
    expect(subscriptions).toHaveLength(1);
    expect(subscriptions[0]).not.toHaveProperty("frameCap");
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
    expect(container.querySelector("[data-browser-card-mask]")).toBeNull();
    expect(container.querySelector("img")?.getAttribute("src")).toBe(browser.image);
  });

  it("preserves the Private lock wipe across unmount and remount when the card is stopped", async () => {
    const privateCard: PreviewCard = { ...baseCard, id: "card-private-remount", image: "https://example.test/stale-cell.png" };
    const { fake, container, remount } = await mountPicture(privateCard, false);
    await emitUnavailable(fake, "private");
    expect(container.textContent).toContain("Private");
    expect(container.querySelector("img")).toBeNull();

    await remount(privateCard, true);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("Private");
  });

  it("drops the retained picture when its preview stream fails (a remote thread's machine lost), also batched with a wipe, so a stopped card shows no old pixels", async () => {
    for (const batched of [false, true]) {
      const card: PreviewCard = { ...baseCard, id: `card-stream-failed-${batched}`, image: "https://example.test/pre-failure.png" };
      const { fake, container, rerender } = await mountWithFakeHost([card]);
      await emitFrame(fake, 1, JPEG_1, { ageMs: 5 });
      expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);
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
    const cardWithFallback: PreviewCard = { ...baseCard, id: "card-disconnect-wipe", image: "https://example.test/pre-private-fallback.png" };
    const { fake, container, rerender } = await mountWithFakeHost([cardWithFallback]);
    await emitFrame(fake, 1, JPEG_1, { ageMs: 5 });
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);

    await act(async () => { fake.drop(); await flushMicrotasks(); });
    expect(container.querySelector("img")).toBeNull();

    await act(async () => { fake.reconnect(); await flushMicrotasks(); });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    expect(container.querySelector("img")).toBeNull();

    await rerender({ stopped: true });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelector("img")).toBeNull();

    const batchedCard: PreviewCard = { ...baseCard, id: "card-disconnect-batched", image: "https://example.test/pre-private-batched.png" };
    await rerender({ cards: [batchedCard], stopped: false });
    await emitFrame(fake, 2, JPEG_2, { ageMs: 5 });
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_2}`);
    await act(async () => { fake.drop(); fake.reconnect(); await flushMicrotasks(); });
    await rerender({ cards: [batchedCard], stopped: true });
    expect(container.querySelector("img")).toBeNull();
  });

  it("renders paired live frames and cursors simultaneously across multiple desktop cards on the same thread (DF-505)", async () => {
    const card1: PreviewCard = { id: "card-notes", threadId: "t-1", runId: "run-1", target: "Notes", bundleId: "com.apple.Notes", thread: "Multi", status: "working", kind: "desktop" };
    const card2: PreviewCard = { id: "card-calc", threadId: "t-1", runId: "run-1", target: "Calculator", bundleId: "com.apple.calculator", thread: "Multi", status: "working", kind: "desktop" };
    const { fake, container } = await mountWithFakeHost([card1, card2]);
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(2);

    await emitFrame(fake, 1, JPEG_1, {
      capturedAt: Date.now(),
      ageMs: 5,
      windowId: 101,
      cursorState: {
        identity: { environmentId: "t-1", runId: "run-1", turnId: "turn-1", targetId: "window:101", generation: 1, sequence: 1 },
        phase: "acting",
        point: { fx: 0.4, fy: 0.4 },
        label: "Agent",
      },
    });
    expect(container.querySelectorAll('img[data-live-frame="true"]')).toHaveLength(2);
    expect(container.querySelectorAll("[data-app-picture-agent-cursor]")).toHaveLength(2);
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
    await emitFrame(fake, 1, "/9j/4AAQSkZJRg==", { capturedAt: Date.now() });
    expect(container.querySelectorAll('img[data-live-frame="true"]')).toHaveLength(1);

    await rerender({ cards: [{ ...activeUnscopedCard, status: "stopped", keepLive: true }] });
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(0);
    expect(container.querySelectorAll("img")).toHaveLength(0);
  });

  it("never fades the card of a browser tab the person holds", async () => {
    vi.useFakeTimers();
    const tab = (id: string): PreviewCard => ({ id, threadId: "t-1", runId: "run-1", target: id, thread: "Browse", status: "stopped", keepLive: true, kind: "browser", tabId: id, runtimeTabId: id });
    noteExplicitBrowserTakeover("t-1", "held.test", true);
    const { fake, container } = await mountWithFakeHost([tab("held.test"), tab("ended.test")]);
    await emitUnavailable(fake, "windowGone");
    await advance(1_600);
    const left = [...container.querySelectorAll("article")];
    reloadPersonHoldsForTests();
    expect(left.map((article) => article.getAttribute("aria-label"))).toEqual([expect.stringContaining("held.test")]);
  });

  it("UI-P2: retains dimmed last frame and auto-dismisses unpinned stopped desktop cards 1.5s after windowGone, while keeping pinned cards with App closed", async () => {
    vi.useFakeTimers();
    const calcCard: PreviewCard = { id: "calc-quit-unpinned", threadId: "t-1", runId: "run-1", target: "Calculator", bundleId: "com.apple.calculator", thread: "Math", status: "stopped", keepLive: true, kind: "desktop" };
    const pinnedCard: PreviewCard = { id: "textedit-quit-pinned", threadId: "t-1", runId: "run-1", target: "TextEdit", bundleId: "com.apple.TextEdit", thread: "Draft", status: "stopped", keepLive: true, kind: "desktop" };
    const { fake, container } = await mountWithFakeHost([calcCard, pinnedCard]);
    const pinButtons = container.querySelectorAll<HTMLButtonElement>('[aria-label="Pin"]');
    expect(pinButtons).toHaveLength(2);
    await act(async () => { pinButtons[1]!.click(); });

    await emitFrame(fake, 1, JPEG_1, { capturedAt: Date.now() });
    expect(container.querySelectorAll('img[data-live-frame="true"]')).toHaveLength(2);
    await emitUnavailable(fake, "windowGone");

    const articlesBefore = container.querySelectorAll("article");
    expect(articlesBefore).toHaveLength(2);
    expect(articlesBefore[0]!.getAttribute("data-auto-dismissing")).toBe("true");
    expect(articlesBefore[0]!.querySelector('img[data-live-frame="true"]')?.className).toContain("opacity-50");
    expect(articlesBefore[1]!.getAttribute("data-auto-dismissing")).not.toBe("true");
    expect(articlesBefore[1]!.textContent).toContain("App closed");

    await advance(1_400);
    expect(container.querySelectorAll("article")).toHaveLength(2);
    await advance(150);
    const remaining = container.querySelectorAll("article");
    expect(remaining).toHaveLength(1);
    expect(remaining[0]!.textContent).toContain("TextEdit");
    expect(remaining[0]!.textContent).toContain("App closed");
  });

  it("fades an unpinned browser card 1.5s after its tab is gone, not between two live steps", async () => {
    vi.useFakeTimers();
    const tab: PreviewCard = { id: "tab-gone", threadId: "t-1", runId: "run-1", target: "example.test", tabId: "tab-1", thread: "Draft", status: "stopped", keepLive: true, kind: "browser" };
    const { fake, container } = await mountWithFakeHost([tab]);
    await emitFrame(fake, 1, JPEG_1, { capturedAt: Date.now() });
    await advance(2_000);
    expect(container.querySelectorAll("article")).toHaveLength(1);

    await emitUnavailable(fake, "windowGone");
    expect(container.querySelector("article")?.getAttribute("data-auto-dismissing")).toBe("true");
    await advance(1_400);
    expect(container.querySelectorAll("article")).toHaveLength(1);
    await advance(150);
    expect(container.querySelectorAll("article")).toHaveLength(0);
  });

  it("keeps a pinned browser card whose tab is gone", async () => {
    vi.useFakeTimers();
    const tab: PreviewCard = { id: "tab-pinned", threadId: "t-1", runId: "run-1", target: "example.test", tabId: "tab-1", thread: "Draft", status: "stopped", keepLive: true, kind: "browser" };
    const { fake, container } = await mountWithFakeHost([tab]);
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
    await emitUnavailable(fake, "windowGone");
    await advance(5_000);
    expect(container.querySelectorAll("article")).toHaveLength(1);
  });

  it("keeps a pinned external browser card alive with idle status across run end without 1.5s dismissal", async () => {
    vi.useFakeTimers();
    const extCard: PreviewCard = {
      id: "browser:t-1:chrome:p1:7",
      threadId: "t-1",
      runId: "run-1",
      target: "docs.test",
      tabId: "chrome:p1:7",
      engine: "chrome",
      thread: "Browse",
      status: "working",
      keepLive: true,
      kind: "browser",
    };
    const { fake, container, rerender } = await mountWithFakeHost([extCard]);
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
    await emitFrame(fake, 1, JPEG_1, { capturedAt: Date.now() });
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);

    // Run ends -> active cards clear, but pinned external browser card transitions to "idle" & stays live.
    await rerender({ cards: [] });
    await advance(2_000);
    expect(container.querySelectorAll("article")).toHaveLength(1);
    expect(container.querySelector('[data-status-tone="idle"]')).not.toBeNull();
    expect(container.querySelector('[aria-label="Stop"]')).toBeNull();
    expect(fake.getPreviewFrameSubscriptions()).toHaveLength(1);
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);
  });

  it("preserves lastLive frame across priorId merge without blanking", async () => {
    const domainOnly: PreviewCard = {
      id: "domain-only-1",
      threadId: "t-1",
      runId: "run-1",
      target: "shop.test",
      thread: "Browse",
      status: "working",
      keepLive: true,
      kind: "browser",
    };
    const { fake, container, render } = await mountPicture(domainOnly);
    await emitFrame(fake, 1, JPEG_1, { capturedAt: Date.now() });
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);

    // Card merges into a tabId-scoped card carrying priorId; lastLive remains visible before new frame arrives.
    const merged: PreviewCard = {
      ...domainOnly,
      id: "browser:t-1:chrome:p1:7",
      priorId: "domain-only-1",
      tabId: "chrome:p1:7",
    };
    await render(merged);
    expect(liveSrc(container)).toBe(`data:image/jpeg;base64,${JPEG_1}`);
  });
});
