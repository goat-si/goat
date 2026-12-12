// @vitest-environment jsdom
import { StrictMode, act } from "react";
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
  resetLiveDeviceFramesForTests,
} from "./livePictureSource.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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

describe("Interactive Live View & Browser Live Frames (X-P0-2)", () => {
  it("HostClient sends surface/tabId on subscribe_preview_frames, routes live_view_* commands without clientRequestId on live_view_input, and notifies live_view_control_changed", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);

    const receivedFrames: PreviewFrameEvent[] = [];
    const unsubscribe = client.subscribePreviewFrames(
      {
        threadId: "t-br",
        surface: "browser",
        tabId: "tab-oauth",
        maxWidth: 640,
        frameIntervalMs: 250,
      },
      (ev) => receivedFrames.push(ev),
    );

    const subFrame = transport.sent.find((f) => f.type === "subscribe_preview_frames");
    expect(subFrame).toMatchObject({
      type: "subscribe_preview_frames",
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
      maxWidth: 640,
      frameIntervalMs: 250,
    });

    const controlUpdates: LiveViewControlState[] = [];
    const offControl = client.subscribeLiveViewControl((control) => controlUpdates.push(control));

    // Take control sends live_view_take_control with surface + tabId and notifies listeners on reply.
    const takePromise = client.liveViewTakeControl({
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
    });
    const takeFrame = transport.sent.find((f) => f.type === "live_view_take_control");
    expect(takeFrame).toMatchObject({
      type: "live_view_take_control",
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
    });
    const humanControl: LiveViewControlState = {
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
      controller: "you",
      canOperate: true,
      generation: 1,
      viewportWidth: 1280,
      viewportHeight: 800,
    };
    transport.emit({
      type: "command_result",
      reqId: (takeFrame as Extract<ClientFrame, { type: "live_view_take_control" }>).reqId,
      ok: true,
      value: { liveViewControl: humanControl },
    });
    const takeResult = await takePromise;
    expect(takeResult.ok).toBe(true);
    expect(controlUpdates).toEqual([humanControl]);

    // liveViewInput sends live_view_input WITHOUT clientRequestId (exact Rust schema contract).
    const inputPromise = client.liveViewInput({
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
      event: { type: "probe", x: 100, y: 200 },
    });
    const inputFrame = transport.sent.find((f) => f.type === "live_view_input");
    expect(inputFrame).toBeDefined();
    expect("clientRequestId" in (inputFrame as Record<string, unknown>)).toBe(false);
    expect(inputFrame).toMatchObject({
      type: "live_view_input",
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
      event: { type: "probe", x: 100, y: 200 },
    });
    transport.emit({
      type: "command_result",
      reqId: (inputFrame as Extract<ClientFrame, { type: "live_view_input" }>).reqId,
      ok: true,
      value: { liveViewInput: { editable: true } },
    });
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
    const releasePromise = client.liveViewReleaseControl({
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
    });
    const releaseFrame = transport.sent.find((f) => f.type === "live_view_release_control");
    expect(releaseFrame).toMatchObject({
      type: "live_view_release_control",
      threadId: "t-br",
      surface: "browser",
      tabId: "tab-oauth",
    });
    transport.emit({
      type: "command_result",
      reqId: (releaseFrame as Extract<ClientFrame, { type: "live_view_release_control" }>).reqId,
      ok: true,
      value: { liveViewControl: revokedControl },
    });
    expect((await releasePromise).ok).toBe(true);

    offControl();
    unsubscribe();
    client.close();
  });

  it("PreviewSessionPicture subscribes browser live frames by the card's scoped runtime tab id", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
    const runtimeTabId = JSON.stringify(["goat2-local", "t-br", null, "tab-1"]);
    const browserCard: PreviewCard = {
      id: "br-live-runtime",
      threadId: "t-br",
      tabId: "tab-1",
      runtimeTabId,
      target: "app.example.test",
      thread: "Headless checkout",
      status: "working",
      kind: "browser",
    };
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      client.close();
    };
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionPicture card={browserCard} />
        </HostProvider>,
      );
    });
    const sub = transport.sent.find((f) => f.type === "subscribe_preview_frames") as
      | Extract<ClientFrame, { type: "subscribe_preview_frames" }>
      | undefined;
    expect(sub).toMatchObject({ surface: "browser", tabId: runtimeTabId });
  });

  it("PreviewSessionPicture renders live browser frames and wires Take control -> mouse/wheel/key input -> Give back", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);

    const browserCard: PreviewCard = {
      id: "br-live-1",
      threadId: "t-br",
      tabId: "tab-1",
      target: "app.example.test",
      thread: "Headless checkout",
      status: "working",
      kind: "browser",
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      client.close();
    };

    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionPicture card={browserCard} interactiveLiveView />
        </HostProvider>,
      );
    });

    const sub = transport.sent.find((f) => f.type === "subscribe_preview_frames") as
      | Extract<ClientFrame, { type: "subscribe_preview_frames" }>
      | undefined;
    expect(sub).toBeDefined();
    expect(sub?.surface).toBe("browser");
    expect(sub?.tabId).toBe("tab-1");

    // Emit a live browser frame -> image renders + Take control pill appears.
    await act(async () => {
      transport.emit({
        type: "preview_frame",
        subId: sub!.subId,
        threadId: "t-br",
        event: {
          type: "frame",
          mime: "image/jpeg",
          width: 1000,
          height: 500,
          data: "AA==",
          capturedAt: Date.now(),
        } as unknown as PreviewFrameEvent,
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
    const takeFrame = transport.sent.find((f) => f.type === "live_view_take_control") as Extract<
      ClientFrame,
      { type: "live_view_take_control" }
    >;
    expect(takeFrame).toBeDefined();
    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: takeFrame.reqId,
        ok: true,
        value: {
          liveViewControl: {
            threadId: "t-br",
            surface: "browser",
            tabId: "tab-1",
            controller: "you",
            canOperate: true,
            generation: 1,
            viewportWidth: 1000,
            viewportHeight: 500,
          },
        },
      });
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
    const wheelFrame = transport.sent.find(
      (f) => f.type === "live_view_input" && f.event.type === "wheel",
    ) as Extract<ClientFrame, { type: "live_view_input" }> | undefined;
    expect(wheelFrame?.event).toEqual({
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
    const mouseFrame = transport.sent.find(
      (f) => f.type === "live_view_input" && f.event.type === "mouse",
    ) as Extract<ClientFrame, { type: "live_view_input" }> | undefined;
    expect(mouseFrame?.event).toMatchObject({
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
    expect(
      buildDevicePreviewScreenshotRequest("http://127.0.0.1:49201", {
        deviceId: "00008130-IOS",
        platform: "ios",
        physical: true,
      }),
    ).toEqual({
      url: "http://127.0.0.1:49201/api/device/physical-ios/00008130-IOS/screenshot",
      method: "GET",
    });
    expect(
      buildDevicePreviewScreenshotRequest("http://127.0.0.1:49201", {
        deviceId: "emulator-5554",
        platform: "android",
        physical: false,
      }),
    ).toEqual({
      url: "http://127.0.0.1:49201/api/device-hub/vendor/serve-emu/api/screenshot?device=emulator-5554",
      method: "POST",
    });
    expect(
      buildDevicePreviewScreenshotRequest("http://127.0.0.1:49201", {
        deviceId: "SIM-1",
        platform: "ios",
        physical: false,
      }),
    ).toEqual({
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
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
    const ctx: HostContextValue = { client, now: () => new Date(), desktop: true, build: null };

    const runningCard: PreviewCard = {
      id: "card-strict",
      threadId: "t-strict",
      target: "Docs",
      thread: "Research",
      status: "working",
      kind: "browser",
      tabId: "tab-strict",
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      client.close();
    };

    await act(async () => {
      root.render(
        <StrictMode>
          <HostProvider value={ctx}>
            <PreviewSessionPicture card={runningCard} />
          </HostProvider>
        </StrictMode>,
      );
    });

    const subs = transport.sent.filter(
      (frame): frame is Extract<ClientFrame, { type: "subscribe_preview_frames" }> =>
        frame.type === "subscribe_preview_frames",
    );
    const sub = subs.at(-1);
    expect(sub).toBeDefined();

    await act(async () => {
      transport.emit({
        type: "preview_frame",
        subId: sub!.subId,
        event: {
          type: "frame",
          mime: "image/jpeg",
          data: "AAAA",
          width: 1280,
          height: 800,
          capturedAt: Date.now(),
        } as PreviewFrameEvent,
      } as unknown as HostFrame);
    });

    expect(container.querySelector("img")?.getAttribute("src")).toBe("data:image/jpeg;base64,AAAA");

    // Transition to stopped: an explicitly stopped card wipes its retained frame (no stale pixels after Stop),
    // still with 0 StrictMode render-phase errors.
    await act(async () => {
      root.render(
        <StrictMode>
          <HostProvider value={ctx}>
            <PreviewSessionPicture card={{ ...runningCard, status: "stopped" }} stopped />
          </HostProvider>
        </StrictMode>,
      );
    });

    expect(container.querySelector('img[src="data:image/jpeg;base64,AAAA"]')).toBeNull();
    expect(errorSpy).not.toHaveBeenCalled();
  });
});
