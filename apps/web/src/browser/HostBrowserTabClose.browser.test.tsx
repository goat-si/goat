// A Browser tab of a thread on another machine shows that machine's live view (RemoteBrowserLiveView). Closing it in the
// right panel must close the real tab there (live_view_close_tab), not only drop it from this panel: before, the agent
// still listed the tab and phones kept "One tab open" and its floating card. Runs in Chromium with the desktop bridge
// (the reported app), the real tab bar and a fake host client. A machine-scoped owner record never reaches this window
// (peers do not forward them), so the owner-closed path is covered for the hosted web in hostBrowserTabClose.test.ts.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";

const bridgeCalls: Array<[string, ...unknown[]]> = [];
const record =
  (name: string) =>
  async (...args: unknown[]) => {
    bridgeCalls.push([name, ...args]);
  };
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({
  platform: "darwin",
  preview: Object.freeze({
    setForwardedShortcuts: record("setForwardedShortcuts"),
    createTab: record("createTab"),
    closeTab: record("closeTab"),
    registerWebview: record("registerWebview"),
    navigate: record("navigate"),
    goBack: record("goBack"),
    goForward: record("goForward"),
    refresh: record("refresh"),
    stopLoading: record("stopLoading"),
    setZoomFactor: record("setZoomFactor"),
    setAudioMuted: record("setAudioMuted"),
    getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
    onStateChange: () => () => undefined,
    onOpenLink: () => () => undefined,
    onAgentTab: () => () => undefined,
    recording: { onInput: () => () => undefined, onPrivate: () => () => undefined },
  }),
});

const { HostProvider } = await import("../host/HostProvider.tsx");
const { emptyState, emptyThread } = await import("../host/store.ts");
const { threadKey } = await import("../host/threadIdentity.ts");
const { thread_card__example } = await import("../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore, selectThreadRightPanelState } = await import("../rightPanelStore");
const { V1Boundary } = await import("../V1Boundary");
const { closeThreadRightPanelTab, rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost } = await import("./Goat2BrowserHost");
const { toastManager } = await import("../components/ui/toast");
await import("./V1BrowserTab");

const MACHINE = { nodeId: "node-b", name: "Mac Studio" };
const REMOTE_KEY = threadKey("t-r", MACHINE);
const ref = rightPanelThreadRef(REMOTE_KEY);

type CloseInput = { readonly threadId: string; readonly machine?: unknown; readonly tabId: string };
type CloseAnswer = { ok: true; value?: unknown } | { ok: false; error: { code: string; reason: string; message: string } };
type OwnerListener = (event: Record<string, unknown>) => void;

function fakeClient(answer: (input: CloseInput) => CloseAnswer | Promise<CloseAnswer>) {
  const state = emptyState();
  state.cards[REMOTE_KEY] = {
    ...thread_card__example,
    id: "t-r",
    title: "Remote web task",
    status: "running",
    activeRunId: "r1",
    archivedAt: null,
    fenced: null,
    machine: MACHINE,
  } as never;
  state.threads[REMOTE_KEY] = { ...emptyThread(REMOTE_KEY, null), lines: [] } as never;
  const snapshot = { state, connection: "open", fromCache: false, outbox: [], demo: null };
  const closes: CloseInput[] = [];
  const flight = { now: 0, most: 0 };
  const owners = new Set<OwnerListener>();
  const base: Record<string, unknown> = {
    getSnapshot: () => snapshot,
    subscribe: () => () => undefined,
    getPreviewDisconnectEpoch: () => 0,
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb({ type: "host_status", remotePreview: true });
      return () => undefined;
    },
    subscribePreviewFrames: () => () => undefined,
    subscribeBrowserOwners: (listener: OwnerListener) => {
      owners.add(listener);
      return () => owners.delete(listener);
    },
    liveViewCloseTab: async (input: CloseInput) => {
      closes.push(input);
      flight.now += 1;
      flight.most = Math.max(flight.most, flight.now);
      try {
        return await answer(input);
      } finally {
        flight.now -= 1;
      }
    },
  };
  const client = new Proxy(base, {
    get: (target, prop) =>
      typeof prop !== "string" || prop === "then" ? undefined : prop in target ? target[prop] : () => () => undefined,
  });
  return { client, closes, flight, emitOwner: (event: Record<string, unknown>) => owners.forEach((listener) => listener(event)) };
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  bridgeCalls.length = 0;
  document.querySelectorAll("[data-sonner-toaster], [data-slot=toast-viewport]").forEach((node) => node.remove());
});

async function mount(client: unknown) {
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:1100px;height:600px";
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    root.unmount();
    row.remove();
  });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null } as never}>
      <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <Goat2BrowserHost />
        <V1ThreadRightPanel threadId={REMOTE_KEY} cwd="/tmp/remote" container={row} />
      </V1Boundary>
    </HostProvider>,
  );
  await expect.poll(() => document.querySelector("[data-right-panel-tabbar]")).not.toBeNull();
}

const surfaceIds = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map((s) => s.id);
const closeButtons = () => [...document.querySelectorAll<HTMLButtonElement>('[data-right-panel-tabbar] button[aria-label^="Close "]')];

function openRemoteTabs(...tabIds: string[]) {
  for (const tabId of tabIds) useRightPanelStore.getState().openBrowser(ref, tabId);
}

it("closing a remote machine's Browser tab with its x closes that tab on the machine", async () => {
  const fake = fakeClient(() => ({ ok: true, value: {} }));
  openRemoteTabs("tab-9");
  await mount(fake.client);
  await expect.poll(() => closeButtons().length).toBe(1);
  await userEvent.click(closeButtons()[0]!);
  await expect.poll(() => fake.closes.length).toBe(1);
  expect(fake.closes[0]).toEqual({ threadId: "t-r", machine: MACHINE, tabId: "tab-9" });
  expect(surfaceIds()).toEqual([]);
  // The page lives on the other machine: no local guest is closed for it.
  expect(bridgeCalls.filter(([name]) => name === "closeTab")).toEqual([]);
});

it("Cmd+W closes the active remote Browser tab on its machine", async () => {
  const fake = fakeClient(() => ({ ok: true, value: {} }));
  openRemoteTabs("tab-1", "tab-2");
  await mount(fake.client);
  await expect.poll(() => closeButtons().length).toBe(2);
  // Cmd+W closes the active tab through the panel's registered closer.
  expect(closeThreadRightPanelTab(REMOTE_KEY)).toBe(true);
  await expect.poll(() => fake.closes).toEqual([{ threadId: "t-r", machine: MACHINE, tabId: "tab-2" }]);
  expect(surfaceIds()).toEqual(["browser:tab-1"]);
});

it("a close the machine refuses puts the tab back and says why", async () => {
  const message = "The person at that machine controls this browser tab, so it stays open.";
  const fake = fakeClient(() => ({ ok: false, error: { code: "conflict", reason: "not_in_control", message } }));
  const toasts = vi.spyOn(toastManager, "add");
  cleanups.push(() => toasts.mockRestore());
  openRemoteTabs("tab-9");
  await mount(fake.client);
  await expect.poll(() => closeButtons().length).toBe(1);
  await userEvent.click(closeButtons()[0]!);
  await expect.poll(() => fake.closes.length).toBe(1);
  await expect.poll(surfaceIds).toEqual(["browser:tab-9"]);
  // Closing the last tab collapsed the panel; the tab comes back in it, shown.
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref)).toMatchObject({ isOpen: true, activeSurfaceId: "browser:tab-9" });
  await expect.poll(() => toasts.mock.calls.length).toBe(1);
  expect(toasts.mock.calls[0]![0]).toMatchObject({ type: "error", title: "Could not close the browser tab", description: message });
});

it("three quick closes reach the machine one at a time, each with its own tab id", async () => {
  // Each answer waits until the test releases it: the next close may only go out after the previous answer.
  const held: Array<() => void> = [];
  const fake = fakeClient(() => new Promise<CloseAnswer>((resolve) => held.push(() => resolve({ ok: true, value: {} }))));
  openRemoteTabs("tab-1", "tab-2", "tab-3");
  await mount(fake.client);
  await expect.poll(() => closeButtons().length).toBe(3);
  for (let index = 0; index < 3; index += 1) await userEvent.click(closeButtons().at(-1)!);
  expect(surfaceIds()).toEqual([]);
  for (const sent of [["tab-3"], ["tab-3", "tab-2"], ["tab-3", "tab-2", "tab-1"]]) {
    await expect.poll(() => fake.closes.map((c) => c.tabId)).toEqual(sent);
    expect(fake.flight.now).toBe(1);
    held.shift()!();
  }
  await expect.poll(() => fake.flight.now).toBe(0);
  expect(fake.flight.most).toBe(1);
});
