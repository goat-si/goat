// @vitest-environment jsdom
// Track 6A-3: a web window without the desktop preview bridge (hosted web over WS). The host's own threads cannot get a
// local <webview>, so their Browser tabs show the host's live browser frames (subscribe_preview_frames, surface
// "browser", no machine), read-only; agent tabs reach the panel from screen_run cells; the engine pill names the engine
// the latest cell on the tab recorded.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import type { PreviewFrameEvent } from "@goat2/contracts-rs";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
delete (window as { goat2Desktop?: unknown }).goat2Desktop;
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
vi.mock("../../../components/preview/PreviewChromeRow", () => ({
  PreviewChromeRow: () => <div data-local-browser-chrome="" />,
}));
vi.mock("./localMachineName", () => ({ useLocalMachineName: () => "cc-04" }));

const { HostProvider } = await import("../../../../host/HostProvider.tsx");
const { emptyState, emptyThread } = await import("../../../../host/store.ts");
const { item, line } = await import("../../../../host/fakeHost.ts");
const { threadKey } = await import("../../../../host/threadIdentity.ts");
const { thread_card__example } = await import("../../../../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore, selectThreadRightPanelState } = await import("../../../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { Goat2BrowserHost } = await import("./Goat2BrowserHost.tsx");
const { V1BrowserTab } = await import("./V1BrowserTab.tsx");

type HostState = ReturnType<typeof emptyState>;
type PreviewSub = { readonly input: Record<string, unknown>; readonly cb: (event: PreviewFrameEvent) => void; closed: boolean };

const AT = "2026-12-09T00:00:00.000Z";
const LOCAL_REF = scopeThreadRef(GOAT2_ENVIRONMENT_ID, "t-l" as never);
const MACHINE = { nodeId: "node-b", name: "Mac Studio" };
const REMOTE_KEY = threadKey("t-r", MACHINE);
const REMOTE_REF = scopeThreadRef(GOAT2_ENVIRONMENT_ID, REMOTE_KEY as never);
const JPEG = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const ASIDE = { device: "Mac Studio", engine: "aside", reason: "Signed in to the site in Aside", attempts: [{ engine: "aside", ok: true }] };

function screenRun(threadId: string, id: string, targets: ReadonlyArray<Record<string, unknown>>, output?: unknown) {
  return line(1, AT, {
    type: "item.completed",
    runId: "r1",
    engineLocator: null,
    item: item(threadId, "r1", id, AT, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      outputMeta: { screenRun: { targets } },
      ...(output === undefined ? {} : { output }),
    }),
  } as never);
}

function hostState(lines: ReturnType<typeof screenRun>[] = [], remoteLines: ReturnType<typeof screenRun>[] = []): HostState {
  const state = emptyState();
  const base = { ...thread_card__example, status: "running", activeRunId: "r1", archivedAt: null, fenced: null };
  state.cards["t-l"] = { ...base, id: "t-l", title: "Host web task", machine: null } as never;
  state.threads["t-l"] = { ...emptyThread("t-l", null), lines } as never;
  state.cards[REMOTE_KEY] = { ...base, id: "t-r", title: "Remote web task", machine: MACHINE } as never;
  state.threads[REMOTE_KEY] = { ...emptyThread(REMOTE_KEY, null), lines: remoteLines } as never;
  return state;
}

function fakeClient(initial: HostState) {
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
    // An older host that does not relay other machines' views: the host's own view needs no relay.
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb({ type: "host_status" });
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
});

async function mount(client: unknown, node: React.ReactNode) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as never}>{node}</HostProvider>);
  });
  cleanup = async () => {
    await act(async () => root.unmount());
    container.remove();
  };
  return { container };
}

describe("Track 6A-3: browser live view over Web WS (no desktop bridge)", () => {
  it("shows the host's live browser frames in a host thread's Browser tab, without a machine or a relay", async () => {
    const fake = fakeClient(hostState());
    const { container } = await mount(fake.client, <V1BrowserTab threadRef={LOCAL_REF} tabId="tab-9" visible surfaces={[]} />);
    expect(container.querySelector("[data-local-browser-chrome]")).toBeNull();
    expect(fake.previewSubs).toHaveLength(1);
    expect(fake.previewSubs[0]?.input).toMatchObject({ threadId: "t-l", surface: "browser", tabId: "tab-9" });
    expect(fake.previewSubs[0]?.input).not.toHaveProperty("machine");
    const view = container.querySelector("[data-goat2-host-browser-tab]");
    expect(view?.getAttribute("data-goat2-host-browser-tab")).toBe("tab-9");
    expect(view?.textContent).toContain("Live view on cc-04");
    expect(container.querySelector("[data-browser-engine-remote-dot]")).toBeNull();

    await act(async () => {
      fake.previewSubs[0]?.cb({ type: "frame", seq: 1, width: 960, height: 600, mime: "image/jpeg", data: JPEG } as never);
    });
    expect(view?.getAttribute("data-remote-browser-state")).toBe("live");
    expect(container.querySelector("img[data-remote-browser-frame]")?.getAttribute("src")).toBe("data:image/jpeg;base64," + JPEG);
  });

  it("registers the host's own agent tabs from screen_run cells as Browser tabs", async () => {
    const fake = fakeClient(hostState());
    await mount(fake.client, <Goat2BrowserHost />);
    await act(async () => {
      fake.publish(hostState([screenRun("t-l", "call-1", [{ kind: "tab", label: "example.com", tabId: "tab-9" }])]));
    });
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, LOCAL_REF).surfaces).toEqual([
      { id: "browser:tab-9", kind: "preview", resourceId: "tab-9" },
    ]);
  });

  it("names the engine and EngineChoice the latest cell on the tab recorded, with the remote dot only for another machine", async () => {
    const fake = fakeClient(
      hostState([], [
        screenRun("t-r", "call-1", [{ kind: "tab", label: "example.com", tabId: "tab-9" }], {
          structuredContent: { status: "ok", value: { cellId: "cell-1", engine: ASIDE } },
        }),
      ]),
    );
    const { container } = await mount(fake.client, <V1BrowserTab threadRef={REMOTE_REF} tabId="tab-9" visible surfaces={[]} />);
    const pill = container.querySelector<HTMLButtonElement>("[data-browser-engine-pill]");
    expect(pill?.getAttribute("data-browser-engine-pill")).toBe("aside");
    expect(pill?.getAttribute("data-browser-engine-remote")).toBe("true");
    await act(async () => pill?.click());
    expect(document.querySelector("[data-browser-engine-popover]")?.textContent).toContain("Signed in to the site in Aside");
  });
});

