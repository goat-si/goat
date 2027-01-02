// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toastManager } from "../components/ui/toast";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { MachineRef, LiveViewControlState, LiveViewInputEvent, PreviewFrameEvent } from "@goat2/contracts-rs";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
delete (window as { goat2Desktop?: unknown }).goat2Desktop;
HTMLImageElement.prototype.decode = async () => {};

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}

const { HostProvider } = await import("../host/HostProvider.tsx");
const { emptyState, emptyThread } = await import("../host/store.ts");
const { threadKey } = await import("../host/threadIdentity.ts");
const { thread_card__example } = await import("../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore, selectThreadRightPanelState } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { V1BrowserTab } = await import("./V1BrowserTab.tsx");
const { useRemoteBrowserTabLabels, useRemoteBrowserTabUrls } = await import("./remoteBrowserTabs.ts");

const MACHINE = { nodeId: "node-b", name: "Mac Studio" };
const REMOTE_KEY = threadKey("t-r", MACHINE);
const REMOTE_REF = scopeThreadRef(GOAT2_ENVIRONMENT_ID, REMOTE_KEY as never);
const HOST_REF = scopeThreadRef(GOAT2_ENVIRONMENT_ID, "t-h" as never);
const JPEG = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";

function buildState() {
  const state = emptyState();
  const base = { ...thread_card__example, status: "running", activeRunId: "r1", archivedAt: null, fenced: null };
  state.cards[REMOTE_KEY] = { ...base, id: "t-r", title: "Remote task", machine: MACHINE } as never;
  state.threads[REMOTE_KEY] = { ...emptyThread(REMOTE_KEY, null), lines: [] } as never;
  state.cards["t-h"] = { ...base, id: "t-h", title: "Hosted task", machine: null } as never;
  state.threads["t-h"] = { ...emptyThread("t-h", null), lines: [] } as never;
  return state;
}

type PreviewSub = {
  readonly input: Record<string, unknown>;
  readonly cb: (event: PreviewFrameEvent) => void;
  closed: boolean;
};

function createFakeClient(takeover?: Promise<void>) {
  const state = buildState();
  const snapshot = { state, connection: "open", fromCache: false, outbox: [], demo: null };
  const previewSubs: PreviewSub[] = [];
  const controlListeners = new Set<(control: LiveViewControlState) => void>();
  const navigateCalls: Array<Record<string, unknown>> = [];
  const takeCalls: Array<Record<string, unknown>> = [];
  const releaseCalls: Array<Record<string, unknown>> = [];
  const inputCalls: Array<Record<string, unknown> & { readonly event: LiveViewInputEvent }> = [];

  const emitControl = (control: LiveViewControlState) => {
    for (const cb of [...controlListeners]) cb(control);
  };

  const scopedControlThreadId = (input: Record<string, unknown>): string => {
    const raw = String(input.threadId);
    const machine = input.machine as MachineRef | undefined;
    return machine ? threadKey(raw, machine) : raw;
  };
  function controlReply(
    input: Record<string, unknown>,
    details: Omit<LiveViewControlState, "threadId" | "surface" | "canOperate">,
  ) {
    const control: LiveViewControlState = {
      threadId: scopedControlThreadId(input),
      surface: "browser",
      canOperate: true,
      ...details,
    };
    emitControl(control);
    return { ok: true, value: { liveViewControl: control } };
  }

  const base: Record<string, unknown> = {
    getSnapshot: () => snapshot,
    subscribe: () => () => undefined,
    getPreviewDisconnectEpoch: () => 0,
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb({ type: "host_status", remotePreview: true });
      return () => undefined;
    },
    subscribePreviewFrames: (input: Record<string, unknown>, cb: (event: PreviewFrameEvent) => void) => {
      const sub: PreviewSub = { input, cb, closed: false };
      previewSubs.push(sub);
      return () => {
        sub.closed = true;
      };
    },
    subscribeLiveViewControl: (cb: (control: LiveViewControlState) => void) => {
      controlListeners.add(cb);
      return () => controlListeners.delete(cb);
    },
    liveViewNavigate: vi.fn(async (input: Record<string, unknown>) => {
      navigateCalls.push(input);
      const tabId = input.openNewTab ? "tab-new-2" : (typeof input.tabId === "string" && input.tabId !== "tab-closed" ? input.tabId : "tab-opened-1");
      return controlReply(input, {
        tabId,
        controller: "none",
        generation: navigateCalls.length,
        viewportWidth: 1280,
        viewportHeight: 800,
      });
    }),
    liveViewTakeControl: vi.fn(async (input: Record<string, unknown>) => {
      takeCalls.push(input);
      if (takeover) await takeover;
      return controlReply(input, {
        tabId: typeof input.tabId === "string" ? input.tabId : "tab-opened-1",
        controller: "you",
        generation: 10 + takeCalls.length,
        viewportWidth: 1440,
        viewportHeight: 810,
      });
    }),
    liveViewReleaseControl: vi.fn(async (input: Record<string, unknown>) => {
      releaseCalls.push(input);
      return controlReply(input, {
        tabId: typeof input.tabId === "string" ? input.tabId : "tab-opened-1",
        controller: "agent",
        generation: 20 + releaseCalls.length,
      });
    }),
    liveViewInput: vi.fn(async (input: Record<string, unknown> & { readonly event: LiveViewInputEvent }) => {
      inputCalls.push(input);
      return { ok: true, value: { liveViewInput: {} } };
    }),
  };

  const client = new Proxy(base, {
    get: (target, prop) =>
      typeof prop !== "string" || prop === "then" ? undefined : prop in target ? target[prop] : () => () => undefined,
  });

  return { client, previewSubs, navigateCalls, takeCalls, releaseCalls, inputCalls, controlReply };
}

let cleanup: (() => Promise<void>) | undefined;
afterEach(async () => {
  await cleanup?.();
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
  useRemoteBrowserTabLabels.setState({ byTab: {} });
  useRemoteBrowserTabUrls.setState({ byTab: {} });
});

async function mountTab(threadRef: typeof REMOTE_REF, tabId: string | null, fake = createFakeClient()) {
  useRightPanelStore.getState().openBrowser(threadRef, tabId);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const renderTab = async (next: string | null) => {
    await act(async () => {
      root.render(
        <HostProvider value={{ client: fake.client, now: () => new Date(), desktop: false, build: null } as never}>
          <V1BrowserTab threadRef={threadRef} tabId={next} visible surfaces={[]} />
        </HostProvider>,
      );
    });
  };
  await renderTab(tabId);
  cleanup = async () => {
    cleanup = undefined;
    await act(async () => root.unmount());
    container.remove();
  };
  const click = (button: string) =>
    act(async () => container.querySelector<HTMLButtonElement>(`[data-remote-browser-${button}]`)!.click());
  return { fake, container, renderTab, click };
}

function emitFrame(sub: PreviewSub | undefined, seq: number, width = 960) {
  return act(async () => {
    sub?.cb({
      type: "frame", seq, width, height: 540, viewportWidth: 1440, viewportHeight: 810, mime: "image/jpeg", data: JPEG,
    });
  });
}

async function submitAddress(input: HTMLInputElement, value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => {
    input.form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
}

describe("interactive RemoteBrowserLiveView (remote + hosted)", () => {
  it("opens a remote tab directly from windowGone (closed) state and replaces the dead surface cleanly", async () => {
    const { fake, container } = await mountTab(REMOTE_REF, "tab-closed");

    // Emit windowGone (no tab open on remote machine yet).
    await act(async () => {
      fake.previewSubs[0]?.cb({ type: "unavailable", reason: "windowGone" });
    });
    expect(container.querySelector("[data-remote-browser-state='closed']")).not.toBeNull();
    // Both toolbar address bar AND empty-state quick-open form are available!
    const addressInput = container.querySelector<HTMLInputElement>("[data-remote-browser-address-input]");
    expect(addressInput).not.toBeNull();
    expect(addressInput?.disabled).toBe(false);
    expect(container.querySelector("[data-remote-browser-empty-open-form]")).not.toBeNull();

    // Submit a URL via the address bar.
    await submitAddress(addressInput!, "example.com/login");

    expect(fake.navigateCalls).toHaveLength(1);
    expect(fake.navigateCalls[0]).toMatchObject({
      threadId: "t-r",
      machine: MACHINE,
      tabId: "tab-closed",
      url: "https://example.com/login",
    });
    // Dead "browser:tab-closed" was replaced in place by "browser:tab-opened-1" (no zombie tab).
    const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, REMOTE_REF);
    expect(panel.surfaces.map((s) => s.id)).toEqual(["browser:tab-opened-1"]);
    expect(panel.activeSurfaceId).toBe("browser:tab-opened-1");
  });

  it("works identically for hosted web (machine === null) from browser:new and supports Take Control + letterboxed input + toolbar nav", async () => {
    const { fake, container, renderTab, click } = await mountTab(HOST_REF, null);

    // Request uses browser-grade stream options (960px, 125ms) and no machine.
    expect(fake.previewSubs[0]?.input).toMatchObject({
      threadId: "t-h",
      surface: "browser",
      maxWidth: 960,
      frameIntervalMs: 125,
    });
    expect(fake.previewSubs[0]?.input).not.toHaveProperty("machine");

    // Open a URL from browser:new.
    const addressInput = container.querySelector<HTMLInputElement>("[data-remote-browser-address-input]")!;
    const toast = vi.spyOn(toastManager, "add");
    // A password is neither searched for nor sent along with its address.
    await submitAddress(addressInput, "user:pa ss@github.com");
    expect(fake.navigateCalls).toEqual([]);
    expect(toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error", description: expect.stringContaining("addresses with a password") }));
    await submitAddress(addressInput, "https://user:pass@github.com");
    expect(fake.navigateCalls[0]).toMatchObject({ threadId: "t-h", url: "https://github.com/" });
    expect(fake.navigateCalls[0]).not.toHaveProperty("machine");

    // Re-render mounted on the newly opened tabId and emit a live frame (960x540 = 16:9, viewport 1440x810).
    const oldTab = Promise.withResolvers<void>();
    HTMLImageElement.prototype.decode = () => oldTab.promise;
    await emitFrame(fake.previewSubs[0], 1);
    await renderTab("tab-opened-1");
    await act(async () => oldTab.resolve());
    expect(container.querySelector("[data-remote-browser-stage]")).toBeNull();
    HTMLImageElement.prototype.decode = async () => {};
    const liveSub = fake.previewSubs[fake.previewSubs.length - 1];
    await emitFrame(liveSub, 1);

    // Address bar retains persisted URL across remount!
    const mountedAddress = container.querySelector<HTMLInputElement>("[data-remote-browser-address-input]");
    expect(mountedAddress?.value).toBe("https://github.com/");
    // It is drawn over the field until somebody edits it.
    const drawn = () => container.querySelector("[data-remote-browser-address]")?.textContent;
    expect(drawn()).toBe("https://github.com");
    const type = (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(mountedAddress, value);
      mountedAddress!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await type("gith");
    expect(drawn()).toBeUndefined();
    await type("https://github.com/");

    // Click Take Control -> banner appears.
    expect(container.querySelector("[data-remote-browser-take-control]")).not.toBeNull();
    await click("take-control");
    expect(fake.takeCalls).toHaveLength(1);
    expect(container.querySelector("[data-remote-browser-control-banner]")).not.toBeNull();

    // Mock 800x800 box around the 16:9 img -> rendered image y:[175..625], x:[0..800].
    const img = container.querySelector<HTMLImageElement>("img[data-remote-browser-frame]")!;
    img.getBoundingClientRect = () =>
      ({ left: 0, top: 0, width: 800, height: 800, right: 800, bottom: 800, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
    const stage = container.querySelector<HTMLDivElement>("[data-remote-browser-stage]")!;

    // Click in letterbox margin (y=50) -> ignored!
    await act(async () => {
      stage.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, clientX: 400, clientY: 50, button: 0 }));
    });
    expect(fake.inputCalls).toHaveLength(0);

    // Click at exact center of rendered image (400, 400) -> maps to (720, 405).
    await act(async () => {
      stage.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, clientX: 400, clientY: 400, button: 0, detail: 1 }));
      stage.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, clientX: 400, clientY: 400, button: 0, detail: 1 }));
    });
    expect(fake.inputCalls.slice(0, 2).map((c) => c.event)).toEqual([
      { type: "mouse", action: "down", x: 720, y: 405, button: "left", buttons: 0, clickCount: 1, modifiers: 0 },
      { type: "mouse", action: "up", x: 720, y: 405, button: "left", buttons: 0, clickCount: 1, modifiers: 0 },
    ]);

    // Wheel scroll at center -> maps to (720, 405) with deltaY and flushes on animation frame.
    await act(async () => {
      stage.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, deltaX: 0, deltaY: 120 }));
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    expect(fake.inputCalls[2]?.event).toEqual({
      type: "wheel",
      x: 720,
      y: 405,
      deltaX: 0,
      deltaY: 120,
      modifiers: 0,
    });

    // Keyboard input: Enter and printable char.
    await act(async () => {
      stage.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "Enter", code: "Enter", keyCode: 13 }));
    });
    expect(fake.inputCalls[3]?.event).toMatchObject({ type: "key", action: "down", key: "Enter", code: "Enter" });

    // Toolbar Back, Forward, and Shift+Click Hard Reload.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-remote-browser-back]")?.click();
      container.querySelector<HTMLButtonElement>("[data-remote-browser-forward]")?.click();
      container
        .querySelector<HTMLButtonElement>("[data-remote-browser-reload]")
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true, shiftKey: true }));
    });
    expect(fake.inputCalls.slice(4).map((c) => c.event)).toEqual([
      { type: "history", direction: "back" },
      { type: "history", direction: "forward" },
      { type: "reload", ignoreCache: true },
    ]);

    // Release control -> banner disappears.
    await click("release-control");
    expect(fake.releaseCalls).toHaveLength(1);
    expect(container.querySelector("[data-remote-browser-control-banner]")).toBeNull();
  });

  it.each(["resize", "private", "captureFailed", "switch", "unmount"])("guards Back during takeover on %s", async (change) => {
    const takeover = Promise.withResolvers<void>();
    const { fake, container, renderTab, click } = await mountTab(REMOTE_REF, "tab-1", createFakeClient(takeover.promise));
    await emitFrame(fake.previewSubs[0], 1);
    await click("back");
    expect(fake.takeCalls).toHaveLength(1);
    expect(fake.inputCalls).toEqual([]);
    if (change === "private" || change === "captureFailed") {
      await act(async () => fake.previewSubs[0]!.cb({ type: "unavailable", reason: change }));
    }
    if (change === "switch") await renderTab("tab-2");
    if (change === "unmount") await cleanup?.();
    else {
      await emitFrame(fake.previewSubs.at(-1), 2, 540);
      expect(container.querySelector<HTMLImageElement>("[data-remote-browser-frame]")?.width).toBe(540);
    }
    await act(async () => takeover.resolve());
    expect(fake.inputCalls).toEqual(change === "resize" ? [{
      threadId: "t-r", machine: MACHINE, surface: "browser", tabId: "tab-1", event: { type: "history", direction: "back" },
    }] : []);
  });

  it("supports New Tab button sending openNewTab: true", async () => {
    const { fake, container, click } = await mountTab(REMOTE_REF, "tab-1");

    await click("new-tab");
    const addressInput = container.querySelector<HTMLInputElement>("[data-remote-browser-address-input]")!;
    await submitAddress(addressInput, "https://docs.rs");

    expect(fake.navigateCalls[0]).toMatchObject({
      threadId: "t-r",
      machine: MACHINE,
      url: "https://docs.rs/",
      openNewTab: true,
    });
    expect(fake.navigateCalls[0]).not.toHaveProperty("tabId");
    // New tab was added alongside tab-1!
    const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, REMOTE_REF);
    expect(panel.surfaces.map((s) => s.id)).toEqual(["browser:tab-1", "browser:tab-new-2"]);
    expect(panel.activeSurfaceId).toBe("browser:tab-new-2");
  });

  it("clears stale takeover state when remote browser:new transitions to a tabId and recovers on not_in_control input errors + IME commits", async () => {
    const fake = createFakeClient();
    let failInputNotInControl = false;
    (fake.client as Record<string, unknown>).liveViewNavigate = async (input: Record<string, unknown>) => {
      fake.navigateCalls.push(input);
      return fake.controlReply(input, { tabId: "tab-existing-1", controller: "you", generation: 10 });
    };
    (fake.client as Record<string, unknown>).liveViewInput = async (input: {
      readonly threadId: string;
      readonly tabId?: string;
      readonly event: LiveViewInputEvent;
    }) => {
      fake.inputCalls.push(input);
      if (failInputNotInControl) {
        return { ok: false, error: { reason: "not_in_control", message: "Take control first." } };
      }
      return { ok: true, value: { liveViewInput: {} } };
    };

    const { container, renderTab, click } = await mountTab(REMOTE_REF, null, fake);
    await emitFrame(fake.previewSubs[0], 1);

    // Take control while mounted as browser:new (tabId === null), then navigate -> server returns
    // tab-existing-1 with controller:"you" while right-panel replaces browser:new -> browser:tab-existing-1.
    await click("take-control");
    expect(container.querySelector("[data-remote-browser-control-banner]")).not.toBeNull();

    const addressInput = container.querySelector<HTMLInputElement>("[data-remote-browser-address-input]")!;
    await submitAddress(addressInput, "https://example.org/next");

    // Remount on the replaced tabId: stale remote controller:"you" was cleared so Take Control is shown!
    await renderTab("tab-existing-1");
    await emitFrame(fake.previewSubs[fake.previewSubs.length - 1], 2);
    expect(container.querySelector("[data-remote-browser-control-banner]")).toBeNull();
    expect(container.querySelector("[data-remote-browser-take-control]")).not.toBeNull();

    // Re-acquire control -> Korean IME compositionend on hidden textarea forwards text input!
    await click("take-control");
    expect(container.querySelector("[data-remote-browser-control-banner]")).not.toBeNull();
    const ime = container.querySelector<HTMLTextAreaElement>("[data-remote-browser-ime]");
    expect(ime).not.toBeNull();
    await act(async () => {
      ime!.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      ime!.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "안녕하세요" }));
    });
    expect(fake.inputCalls.some((c) => c.event.type === "text" && c.event.text === "안녕하세요")).toBe(true);

    // If a subsequent input returns { ok: false, error: { reason: "not_in_control" } }, the stale
    // Controlling banner clears immediately and recovers to Take Control.
    failInputNotInControl = true;
    await click("reload");
    expect(container.querySelector("[data-remote-browser-control-banner]")).toBeNull();
    expect(container.querySelector("[data-remote-browser-take-control]")).not.toBeNull();
  });

  it("implicitly takes control on first qualifying pointerdown or wheel while mouse hover and bare modifier keys never take control", async () => {
    const { fake, container } = await mountTab(HOST_REF, "tab-1");
    await emitFrame(fake.previewSubs[0], 1);

    const img = container.querySelector<HTMLImageElement>("img[data-remote-browser-frame]")!;
    img.getBoundingClientRect = () =>
      ({ left: 0, top: 0, width: 800, height: 800, right: 800, bottom: 800, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
    const stage = container.querySelector<HTMLDivElement>("[data-remote-browser-stage]")!;

    // Mouse hover (pointermove without buttons) and bare modifier keydown MUST NOT take control.
    await act(async () => {
      stage.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 400, clientY: 400, buttons: 0 }));
      stage.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Shift", code: "ShiftLeft", shiftKey: true }));
    });
    expect(fake.takeCalls).toHaveLength(0);
    expect(fake.inputCalls).toHaveLength(0);

    // Quick pointerdown + pointerup while takeControl RPC is pending queues and delivers BOTH down & up.
    await act(async () => {
      stage.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, button: 0, buttons: 1 }));
      stage.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, cancelable: true, clientX: 400, clientY: 400, button: 0, buttons: 0 }));
    });
    expect(fake.takeCalls).toHaveLength(1);
    expect(fake.inputCalls.map((c) => c.event)).toMatchObject([
      { type: "mouse", action: "down", x: 720, y: 405 },
      { type: "mouse", action: "up", x: 720, y: 405 },
    ]);
  });
});
