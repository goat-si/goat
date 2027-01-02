// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio integration tests covering remoteBrowserTabs.ts, remoteBrowserHooks.ts, V1BrowserTab.tsx, RemoteBrowserLiveView.tsx, and RemoteBrowserToolbar.tsx
// Part 6A: a thread on another machine opens Browser tabs there (screen.openTab / screen.tab). This window shows them as
// right-panel Browser tabs fed by that machine's live browser frames (ui_remote_panels.browser_preview/1), never a local
// <webview>.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { PreviewFrameEvent } from "@goat2/contracts-rs";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The desktop app (window.goat2Desktop.preview present): the symptom was reported there.
const desktopCalls: string[] = [];
const recordCall = (name: string) => async () => {
  desktopCalls.push(name);
};
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({
  platform: "darwin",
  preview: Object.freeze({
    setForwardedShortcuts: recordCall("setForwardedShortcuts"),
    createTab: recordCall("createTab"),
    closeTab: recordCall("closeTab"),
    registerWebview: recordCall("registerWebview"),
    navigate: recordCall("navigate"),
    goBack: recordCall("goBack"),
    goForward: recordCall("goForward"),
    refresh: recordCall("refresh"),
    stopLoading: recordCall("stopLoading"),
    setZoomFactor: recordCall("setZoomFactor"),
    setAudioMuted: recordCall("setAudioMuted"),
    captureScreenshot: recordCall("captureScreenshot"),
    getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
    onStateChange: () => () => undefined,
    onOpenLink: () => () => undefined,
    onAgentTab: () => () => undefined,
    recording: {
      startScreencast: recordCall("startScreencast"),
      stopScreencast: recordCall("stopScreencast"),
      save: recordCall("save"),
      onInput: () => () => undefined,
      onPrivate: () => () => undefined,
    },
  }),
  onMenuAction: () => () => undefined,
  getWindowZoomFactor: () => 1,
});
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
// The local Browser chrome (address bar) needs GT's runtime; a marker stands in for it so a local tab body shows up as
// an assertion failure instead of a crash.
vi.mock("../components/preview/PreviewChromeRow", () => ({
  PreviewChromeRow: () => <div data-local-browser-chrome="" />,
}));

const { HostProvider } = await import("../host/HostProvider.tsx");
const { emptyState, emptyThread } = await import("../host/store.ts");
const { item, line } = await import("../host/fakeHost.ts");
const { threadKey } = await import("../host/threadIdentity.ts");
const { thread_card__example } = await import("../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore, selectThreadRightPanelState } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { Goat2BrowserHost } = await import("./Goat2BrowserHost.tsx");
const { V1BrowserTab } = await import("./V1BrowserTab.tsx");

type HostState = ReturnType<typeof emptyState>;
type PreviewSub = {
  readonly input: Record<string, unknown>;
  readonly cb: (event: PreviewFrameEvent) => void;
  closed: boolean;
};

const AT = "2026-12-09T00:00:00.000Z";
const MACHINE = { nodeId: "node-b", name: "Mac Studio" };
const REMOTE_KEY = threadKey("t-r", MACHINE);
const PANEL_REF = scopeThreadRef(GOAT2_ENVIRONMENT_ID, REMOTE_KEY as never);
const JPEG = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";

function screenRun(threadId: string, runId: string, id: string, targets: ReadonlyArray<Record<string, unknown>>) {
  return line(1, AT, {
    type: "item.completed",
    runId,
    engineLocator: null,
    item: item(threadId, runId, id, AT, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      outputMeta: { screenRun: { targets } },
    }),
  } as never);
}

function remoteState(lines: ReturnType<typeof screenRun>[], activeRunId: string | null = "r1"): HostState {
  const state = emptyState();
  state.cards[REMOTE_KEY] = {
    ...thread_card__example,
    id: "t-r",
    title: "Remote web task",
    status: activeRunId ? "running" : "idle",
    activeRunId,
    archivedAt: null,
    fenced: null,
    machine: MACHINE,
  } as never;
  state.threads[REMOTE_KEY] = { ...emptyThread(REMOTE_KEY, null), lines } as never;
  return state;
}

function fakeClient(initial: HostState, options: { remotePreview?: boolean } = {}) {
  const listeners = new Set<() => void>();
  let snapshot = { state: initial, connection: "open", fromCache: false, outbox: [], demo: null };
  const previewSubs: PreviewSub[] = [];
  const base: Record<string, unknown> = {
    getSnapshot: () => snapshot,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getPreviewDisconnectEpoch: () => 0,
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb({ type: "host_status", ...(options.remotePreview === false ? {} : { remotePreview: true }) });
      return () => undefined;
    },
    subscribePreviewFrames: (input: Record<string, unknown>, cb: (event: PreviewFrameEvent) => void) => {
      const sub: PreviewSub = { input, cb, closed: false };
      previewSubs.push(sub);
      return () => {
        sub.closed = true;
      };
    },
  };
  // Every other HostClient subscription the app-root host wires is inert here.
  const client = new Proxy(base, {
    get: (target, prop) =>
      typeof prop !== "string" || prop === "then" ? undefined : prop in target ? target[prop] : () => () => undefined,
  });
  return {
    client,
    previewSubs,
    publish(state: HostState) {
      snapshot = { ...snapshot, state };
      for (const listener of [...listeners]) listener();
    },
  };
}

let cleanup: (() => Promise<void>) | undefined;
afterEach(async () => {
  await cleanup?.();
  cleanup = undefined;
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
  desktopCalls.length = 0;
});

async function mount(client: unknown, node: React.ReactNode) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const render = async (next: React.ReactNode) => {
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null } as never}>{next}</HostProvider>,
      );
    });
  };
  await render(node);
  cleanup = async () => {
    await act(async () => root.unmount());
    container.remove();
  };
  return { container, render };
}

function panelSurfaces() {
  return selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, PANEL_REF).surfaces;
}

describe("remote thread Browser tabs", () => {
  it("adds a right-panel Browser tab when the remote agent's screen.tab() cell completes, once per tab", async () => {
    const fake = fakeClient(remoteState([]));
    await mount(fake.client, <Goat2BrowserHost />);
    expect(panelSurfaces()).toEqual([]);

    await act(async () => {
      fake.publish(remoteState([screenRun("t-r", "r1", "call-1", [{ kind: "tab", label: "example.com", tabId: "tab-9" }])]));
    });
    expect(panelSurfaces()).toEqual([{ id: "browser:tab-9", kind: "preview", resourceId: "tab-9" }]);
    // Registered in the background: the panel stays closed, and with nothing selected it selects the new tab.
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, PANEL_REF)).toMatchObject({
      isOpen: false,
      activeSurfaceId: "browser:tab-9",
    });
    // No local guest for a tab that lives on another machine.
    expect(desktopCalls).not.toContain("createTab");

    // A tab the person closed does not come back from a later cell on the same tab; a new tab does.
    await act(async () => {
      useRightPanelStore.getState().closeSurface(PANEL_REF, "browser:tab-9");
    });
    await act(async () => {
      fake.publish(
        remoteState([
          screenRun("t-r", "r1", "call-1", [{ kind: "tab", label: "example.com", tabId: "tab-9" }]),
          screenRun("t-r", "r1", "call-2", [
            { kind: "tab", label: "example.com", tabId: "tab-9" },
            { kind: "tab", label: "github.com", tabId: "tab-10" },
          ]),
        ]),
      );
    });
    expect(panelSurfaces().map((surface) => surface.id)).toEqual(["browser:tab-10"]);
  });

  it("ignores tabs from an earlier run, app targets and local threads", async () => {
    const state = remoteState([
      screenRun("t-r", "r0", "old", [{ kind: "tab", label: "old.com", tabId: "tab-old" }]),
      screenRun("t-r", "r1", "app", [{ kind: "app", label: "Notes", bundleId: "com.apple.Notes" }]),
    ]);
    state.cards.local = { ...thread_card__example, id: "local", activeRunId: "r1", archivedAt: null, fenced: null, machine: null } as never;
    state.threads.local = {
      ...emptyThread("local", null),
      lines: [screenRun("local", "r1", "loc", [{ kind: "tab", label: "local.dev", tabId: "tab-local" }])],
    } as never;
    const fake = fakeClient(state);
    await mount(fake.client, <Goat2BrowserHost />);
    expect(useRightPanelStore.getState().byThreadKey).toEqual({});
  });

  it("renders the remote machine's live browser frames in the Browser tab instead of a local webview", async () => {
    const fake = fakeClient(remoteState([]));
    const { container } = await mount(
      fake.client,
      <V1BrowserTab threadRef={PANEL_REF} tabId="tab-9" visible surfaces={[]} />,
    );
    expect(container.querySelector("[data-goat2-browser-tab]")).toBeNull();
    expect(container.querySelector("[data-local-browser-chrome]")).toBeNull();
    expect(desktopCalls).not.toContain("createTab");
    expect(fake.previewSubs).toHaveLength(1);
    expect(fake.previewSubs[0]?.input).toMatchObject({
      threadId: "t-r",
      machine: MACHINE,
      surface: "browser",
      tabId: "tab-9",
    });
    expect(fake.previewSubs[0]?.input.frameCap).not.toHaveProperty("maxFps");
    const view = container.querySelector("[data-goat2-remote-browser-tab]");
    expect(view?.getAttribute("data-remote-browser-state")).toBe("connecting");
    expect(view?.textContent).toContain("Mac Studio");
    expect(container.querySelector("[data-browser-engine-remote-dot]")).not.toBeNull();

    const image = new Image();
    vi.stubGlobal("Image", function () { return image; });
    try {
      await act(async () => fake.previewSubs[0]?.cb({
        type: "frame", seq: 1, width: 960, height: 600, mime: "image/jpeg", data: JPEG,
      }));
      expect(container.querySelector("[data-remote-browser-stage]")).toBeNull();
      await act(async () => { image.dispatchEvent(new Event("load")); });
    } finally {
      vi.unstubAllGlobals();
    }
    expect(view?.getAttribute("data-remote-browser-state")).toBe("live");
    expect(container.querySelector("img[data-remote-browser-frame]")?.getAttribute("src")).toBe("data:image/jpeg;base64," + JPEG);

    await act(async () => {
      fake.previewSubs[0]?.cb({ type: "unavailable", reason: "unsupported" });
    });
    expect(view?.getAttribute("data-remote-browser-state")).toBe("unsupported");
    expect(container.querySelector("img[data-remote-browser-frame]")).toBeNull();
    expect(view?.textContent).toContain("Mac Studio isn’t sharing a live browser view");
  });

  it("says the connected host cannot relay remote live views instead of waiting on a blank picture", async () => {
    const fake = fakeClient(remoteState([]), { remotePreview: false });
    const { container } = await mount(
      fake.client,
      <V1BrowserTab threadRef={PANEL_REF} tabId="tab-9" visible surfaces={[]} />,
    );
    expect(fake.previewSubs).toHaveLength(0);
    const view = container.querySelector("[data-goat2-remote-browser-tab]");
    expect(view?.getAttribute("data-remote-browser-state")).toBe("relay-off");
    expect(view?.textContent).toContain("Update the GOAT 2 host");
  });

  it("streams nothing while the tab is hidden and stops when it hides", async () => {
    const fake = fakeClient(remoteState([]));
    const { render } = await mount(
      fake.client,
      <V1BrowserTab threadRef={PANEL_REF} tabId="tab-9" visible={false} surfaces={[]} />,
    );
    expect(fake.previewSubs).toHaveLength(0);
    await render(<V1BrowserTab threadRef={PANEL_REF} tabId="tab-9" visible surfaces={[]} />);
    expect(fake.previewSubs).toHaveLength(1);
    await render(<V1BrowserTab threadRef={PANEL_REF} tabId="tab-9" visible={false} surfaces={[]} />);
    expect(fake.previewSubs[0]?.closed).toBe(true);
  });

  it("surfaces connected chrome:* external tabs in the Desktop right panel and toggles Follow Active Tab", async () => {
    const localRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, "t-local" as never);
    const state = remoteState([]);
    state.cards["t-local"] = {
      ...thread_card__example,
      id: "t-local",
      activeRunId: "r1",
      archivedAt: null,
      fenced: null,
      machine: null,
    } as never;
    state.threads["t-local"] = {
      ...emptyThread("t-local", null),
      lines: [
        screenRun("t-local", "r1", "ext-1", [{ kind: "tab", label: "chrome.example", tabId: "chrome:p1:7" }]),
      ],
    } as never;
    const fake = fakeClient(state);

    // Even on Desktop (where previewBridge !== null), chrome:* external tabs register in the right panel.
    await mount(fake.client, <Goat2BrowserHost />);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, localRef).surfaces).toEqual([
      { id: "browser:chrome:p1:7", kind: "preview", resourceId: "chrome:p1:7" },
    ]);

    // V1BrowserTab renders RemoteBrowserLiveView (no local webview) and supports Follow Active Tab toggle.
    const { container } = await mount(
      fake.client,
      <V1BrowserTab threadRef={localRef} tabId="chrome:p1:7" visible surfaces={[]} />,
    );
    expect(container.querySelector("[data-goat2-browser-tab]")).toBeNull();
    expect(desktopCalls).not.toContain("createTab");
    expect(fake.previewSubs).toHaveLength(1);
    expect(fake.previewSubs[0]?.input).toMatchObject({
      threadId: "t-local",
      surface: "browser",
      tabId: "chrome:p1:7",
    });

    const toggle = container.querySelector<HTMLButtonElement>("[data-remote-browser-follow-active]");
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-pressed")).toBe("false");

    await act(async () => {
      toggle?.click();
    });
    expect(toggle?.getAttribute("aria-pressed")).toBe("true");
    expect(fake.previewSubs).toHaveLength(2);
    expect(fake.previewSubs[0]?.closed).toBe(true);
    expect(fake.previewSubs[1]?.input.threadId).toBe("t-local");
    expect(fake.previewSubs[1]?.input.surface).toBe("browser");
    expect(fake.previewSubs[1]?.input.tabId).toBe("chrome:follow-active");
  });
});

