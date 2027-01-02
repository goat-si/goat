// @vitest-environment jsdom
import { StrictMode, act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, LiveViewControlState, PreviewFrameEvent } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import {
  buildDevicePreviewScreenshotRequest,
  type LiveDevicePreviewTarget,
  resetLiveDeviceFramesForTests,
} from "./livePictureSource.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
HTMLImageElement.prototype.decode = async () => {};

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();

  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(): () => void {
    return () => {};
  }
  close(): void {}
  reply(reqId: string, value: NonNullable<Extract<HostFrame, { type: "command_result" }>["value"]>) {
    this.emit({ type: "command_result", reqId, ok: true, value });
  }
  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
}

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetLiveDeviceFramesForTests();
  vi.restoreAllMocks();
});

function jpegFrame(width: number, height: number, data: string): PreviewFrameEvent {
  return { type: "frame", mime: "image/jpeg", width, height, data, capturedAt: Date.now() } as PreviewFrameEvent;
}

function grantBrowser(tabId: string, viewportWidth: number, viewportHeight: number): LiveViewControlState {
  return {
    threadId: "t-br",
    surface: "browser",
    tabId,
    controller: "you",
    canOperate: true,
    generation: 1,
    viewportWidth,
    viewportHeight,
  };
}

function scriptedClient() {
  const transport = new ScriptedTransport();
  const options = { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1];
  return { transport, client: new HostClient(transport, options) };
}

function pictureHost({ desktop, strict }: { desktop: boolean; strict: boolean }) {
  const { transport, client } = scriptedClient();
  const ctx: HostContextValue = { client, now: () => new Date(), desktop, build: null };
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
    client.close();
  };
  const render = (picture: ReactNode) => act(async () => {
    const tree = <HostProvider value={ctx}>{picture}</HostProvider>;
    root.render(strict ? <StrictMode>{tree}</StrictMode> : tree);
  });
  return { transport, container, render };
}

async function mountBrowser(card: Pick<PreviewCard, "id" | "runtimeTabId">, options: { interactiveLiveView?: true } = {}) {
  const host = pictureHost({ desktop: false, strict: false });
  const browser: PreviewCard = {
    ...card,
    threadId: "t-br",
    tabId: "tab-1",
    target: "app.example.test",
    thread: "Headless checkout",
    status: "working",
    kind: "browser",
  };
  await host.render(<PreviewSessionPicture card={browser} {...options} />);
  return host;
}

describe("Interactive Live View & Browser Live Frames (X-P0-2)", () => {
  it("HostClient sends surface/tabId on subscribe_preview_frames, routes live_view_* commands without clientRequestId on live_view_input, and notifies live_view_control_changed", async () => {
    const { transport, client } = scriptedClient();

    const browserTarget = () => ({ threadId: "t-br", surface: "browser", tabId: "tab-oauth" } as const);
    const expectedTarget = { threadId: "t-br", surface: "browser", tabId: "tab-oauth" };
    const receivedFrames: PreviewFrameEvent[] = [];
    const unsubscribe = client.subscribePreviewFrames(
      {
        ...browserTarget(),
        maxWidth: 640,
        frameIntervalMs: 250,
      },
      (ev) => receivedFrames.push(ev),
    );

    const subFrame = transport.sent.find((f) => f.type === "subscribe_preview_frames");
    expect(subFrame).toMatchObject({
      type: "subscribe_preview_frames",
      ...expectedTarget,
      maxWidth: 640,
      frameIntervalMs: 250,
    });

    const controlUpdates: LiveViewControlState[] = [];
    const offControl = client.subscribeLiveViewControl((control) => controlUpdates.push(control));

    // Take control sends live_view_take_control with surface + tabId and notifies listeners on reply.
    const takePromise = client.liveViewTakeControl(browserTarget());
    const takeFrame = transport.sent.find((f) => f.type === "live_view_take_control");
    expect(takeFrame).toMatchObject({ type: "live_view_take_control", ...expectedTarget });
    const humanControl = grantBrowser("tab-oauth", 1280, 800);
    transport.reply(takeFrame!.reqId, { liveViewControl: humanControl });
    const takeResult = await takePromise;
    expect(takeResult.ok).toBe(true);
    expect(controlUpdates).toEqual([humanControl]);

    // liveViewInput sends live_view_input WITHOUT clientRequestId (exact Rust schema contract).
    const inputPromise = client.liveViewInput({
      ...browserTarget(),
      event: { type: "probe", x: 100, y: 200 },
    });
    const inputFrame = transport.sent.find((f) => f.type === "live_view_input");
    expect(inputFrame).toBeDefined();
    expect("clientRequestId" in inputFrame!).toBe(false);
    expect(inputFrame).toMatchObject({
      type: "live_view_input",
      ...expectedTarget,
      event: { type: "probe", x: 100, y: 200 },
    });
    transport.reply(inputFrame!.reqId, { liveViewInput: { editable: true } });
    const inputResult = await inputPromise;
    expect(inputResult.ok).toBe(true);
    expect(inputResult.value?.liveViewInput?.editable).toBe(true);

    // Pushed live_view_control_changed frame updates listeners immediately.
    const revokedControl: LiveViewControlState = {
      ...humanControl,
      controller: "agent",
      canOperate: false,
      generation: 2,
    };
    transport.emit({ type: "live_view_control_changed", control: revokedControl });
    expect(controlUpdates.at(-1)).toEqual(revokedControl);

    // Release control sends live_view_release_control.
    const releasePromise = client.liveViewReleaseControl(browserTarget());
    const releaseFrame = transport.sent.find((f) => f.type === "live_view_release_control");
    expect(releaseFrame).toMatchObject({ type: "live_view_release_control", ...expectedTarget });
    transport.reply(releaseFrame!.reqId, { liveViewControl: revokedControl });
    expect((await releasePromise).ok).toBe(true);

    offControl();
    unsubscribe();
    client.close();
  });

  it("PreviewSessionPicture subscribes browser live frames by the card's scoped runtime tab id", async () => {
    const runtimeTabId = JSON.stringify(["goat2-local", "t-br", null, "tab-1"]);
    const { transport } = await mountBrowser({ id: "br-live-runtime", runtimeTabId });
    const sub = transport.sent.find((f) => f.type === "subscribe_preview_frames");
    expect(sub).toMatchObject({ surface: "browser", tabId: runtimeTabId });
  });

  it("PreviewSessionPicture renders live browser frames and wires Take control -> mouse/wheel/key input -> Give back", async () => {
    const { transport, container } = await mountBrowser({ id: "br-live-1" }, { interactiveLiveView: true });
    const sub = transport.sent.find((f) => f.type === "subscribe_preview_frames");
    expect(sub).toBeDefined();
    expect(sub?.surface).toBe("browser");
    expect(sub?.tabId).toBe("tab-1");

    // Emit a live browser frame -> image renders + Take control pill appears.
    await act(async () => {
      transport.emit({
        type: "preview_frame",
        subId: sub!.subId,
        threadId: "t-br",
        event: jpegFrame(1000, 500, "AA=="),
      });
    });

    expect(container.querySelector('img[data-live-frame="true"]')).not.toBeNull();
    const takeBtn = container.querySelector<HTMLButtonElement>("[data-live-view-take-control]");
    expect(takeBtn).not.toBeNull();

    // Click Take control -> host grants human control -> flips to Give back + interactive surface.
    await act(async () => {
      takeBtn?.click();
      await Promise.resolve();
    });
    const takeFrame = transport.sent.find((f) => f.type === "live_view_take_control");
    expect(takeFrame).toBeDefined();
    await act(async () => {
      transport.reply(takeFrame!.reqId, { liveViewControl: grantBrowser("tab-1", 1000, 500) });
    });

    const interactiveSurface = container.querySelector<HTMLDivElement>('[data-live-view-interactive="true"]')!;
    expect(interactiveSurface).not.toBeNull();
    vi.spyOn(interactiveSurface, "getBoundingClientRect").mockReturnValue({
      left: 0,
      top: 0,
      width: 500,
      height: 250,
      right: 500,
      bottom: 250,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    const inputEvent = (type: "wheel" | "mouse") =>
      transport.sent
        .filter((frame) => frame.type === "live_view_input")
        .find((frame) => frame.event.type === type)?.event;

    // Non-passive wheel event cancels default, clamps oversized deltas to [-32768, 32768], and sends scaled coords.
    const wheel = new WheelEvent("wheel", {
      clientX: 250,
      clientY: 125,
      deltaX: -99999,
      deltaY: 99999,
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      interactiveSurface.dispatchEvent(wheel);
    });
    expect(wheel.defaultPrevented).toBe(true);
    expect(inputEvent("wheel")).toEqual({
      type: "wheel",
      x: 500,
      y: 250,
      deltaX: -32768,
      deltaY: 32768,
      modifiers: 0,
    });

    // Pointer down clamps 5-button mouse bitmask (buttons & 7) and rapid clicks (<= 10).
    const pointerDown = new MouseEvent("pointerdown", {
      clientX: 100,
      clientY: 50,
      button: 0,
      buttons: 31,
      detail: 15,
      bubbles: true,
    });
    act(() => {
      interactiveSurface.dispatchEvent(pointerDown);
    });
    expect(inputEvent("mouse")).toMatchObject({
      type: "mouse",
      action: "down",
      x: 200,
      y: 100,
      button: "left",
      buttons: 7,
      clickCount: 10,
    });

    // Click Give back -> sends live_view_release_control.
    const releaseBtn = container.querySelector<HTMLButtonElement>("[data-live-view-release-control]");
    expect(releaseBtn).not.toBeNull();
    await act(async () => {
      releaseBtn?.click();
      await Promise.resolve();
    });
    const releaseFrame = transport.sent.find((f) => f.type === "live_view_release_control");
    expect(releaseFrame).toMatchObject({
      type: "live_view_release_control",
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-1",
    });
  });

  it("streams portrait live device frames for physical iOS and simulator/Android cards and revokes blob URLs on unmount (C-F06)", async () => {
    const request = (target: LiveDevicePreviewTarget) =>
      buildDevicePreviewScreenshotRequest("http://127.0.0.1:49201", target);
    expect(request({ deviceId: "00008130-IOS", platform: "ios", physical: true })).toEqual({
      url: "http://127.0.0.1:49201/api/device/physical-ios/00008130-IOS/screenshot",
      method: "GET",
    });
    expect(request({ deviceId: "emulator-5554", platform: "android", physical: false })).toEqual({
      url: "http://127.0.0.1:49201/api/device-hub/vendor/serve-emu/api/screenshot?device=emulator-5554",
      method: "POST",
    });
    expect(request({ deviceId: "SIM-1", platform: "ios", physical: false })).toEqual({
      url: "http://127.0.0.1:49201/api/device-hub/vendor/serve-sim/api/screenshot?device=SIM-1",
      method: "POST",
    });

    const prevHost = window.goat2Host;
    const prevFetch = globalThis.fetch;
    const prevCreateObjectURL = URL.createObjectURL;
    const prevRevokeObjectURL = URL.revokeObjectURL;
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "secret-tok" };

    const seenRequests: Array<{ url: string; method: string; auth: string | null }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const headers = new Headers(init?.headers);
      seenRequests.push({
        url: String(input),
        method: init?.method ?? "GET",
        auth: headers.get("Authorization"),
      });
      return new Response(new Uint8Array([137, 80, 78, 71]), {
        status: 200,
        headers: { "content-type": "image/png" },
      });
    }) as typeof fetch;

    const createObjectURL = vi.fn(() => "blob:device-frame-1");
    const revokeObjectURL = vi.fn();
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;

    const deviceCard: PreviewCard = {
      id: "dev-live-1",
      threadId: "t-phone",
      target: "Jun iPhone",
      thread: "Mobile flow",
      status: "working",
      kind: "device",
      deviceId: "00008130-IOS",
      deviceHostId: "local",
      devicePlatform: "ios",
      devicePhysical: true,
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      window.goat2Host = prevHost as typeof window.goat2Host & {};
      globalThis.fetch = prevFetch;
      URL.createObjectURL = prevCreateObjectURL;
      URL.revokeObjectURL = prevRevokeObjectURL;
    };

    await act(async () => {
      root.render(<PreviewSessionPicture card={deviceCard} />);
    });

    await vi.waitFor(() => {
      const img = container.querySelector<HTMLImageElement>('img[data-device-live-frame="true"]');
      expect(img).not.toBeNull();
      expect(img?.getAttribute("src")).toBe("blob:device-frame-1");
    });

    expect(seenRequests[0]).toEqual({
      url: "http://127.0.0.1:49201/api/device/physical-ios/00008130-IOS/screenshot",
      method: "GET",
      auth: "Bearer secret-tok",
    });

    // Unmounting stops polling and revokes the blob URL (0 leaked object URLs).
    cleanup();
    cleanup = null;
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:device-frame-1");
  });

  it("commits retained frame memory outside render under StrictMode without render-phase setState warnings (R3-A-P2-2)", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const { transport, container, render } = pictureHost({ desktop: true, strict: true });
    const runningCard: PreviewCard = {
      id: "card-strict",
      threadId: "t-strict",
      target: "Docs",
      thread: "Research",
      status: "working",
      kind: "browser",
      tabId: "tab-strict",
    };

    await render(<PreviewSessionPicture card={runningCard} />);

    const subs = transport.sent.filter((frame) => frame.type === "subscribe_preview_frames");
    const sub = subs.at(-1);
    expect(sub).toBeDefined();

    await act(async () => {
      transport.emit({
        type: "preview_frame",
        subId: sub!.subId,
        event: jpegFrame(1280, 800, "AAAA"),
      } as unknown as HostFrame);
    });

    expect(container.querySelector("img")?.getAttribute("src")).toBe("data:image/jpeg;base64,AAAA");

    // Transition to stopped: an explicitly stopped card wipes its retained frame (no stale pixels after Stop),
    // still with 0 StrictMode render-phase errors.
    await render(<PreviewSessionPicture card={{ ...runningCard, status: "stopped" }} stopped />);

    expect(container.querySelector('img[src="data:image/jpeg;base64,AAAA"]')).toBeNull();
    expect(errorSpy).not.toHaveBeenCalled();
  });
});
