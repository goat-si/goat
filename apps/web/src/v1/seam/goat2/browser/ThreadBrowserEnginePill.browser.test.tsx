// P3-11 in Chromium: the real GOAT browser panel under a host whose latest goat_screen_run cell fell back from
// Aside to GOAT browser. The address row shows the engine pill (it hides only when nothing was skipped), and its
// popover names the reason and every attempt. Also writes the PR evidence capture.
import type { EngineChoice } from "@goat2/contracts-rs";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";

type Listener = (tabId: string, state: unknown) => void;
const listeners = new Set<Listener>();
type AgentTabListener = (request: { action: "open"; threadKey: string; tabId: string; url: string } | { action: "close"; threadKey: string; tabId: string }) => void;
const agentTabListeners = new Set<AgentTabListener>();
const calls: Array<[string, ...unknown[]]> = [];
const record =
  (name: string) =>
  async (...args: unknown[]) => {
    calls.push([name, ...args]);
  };
const fakePreview = Object.freeze({
  setForwardedShortcuts: record("setForwardedShortcuts"),
  createTab: record("createTab"),
  closeTab: record("closeTab"),
  registerWebview: record("registerWebview"),
  navigate: record("navigate"),
  goBack: record("goBack"),
  goForward: record("goForward"),
  refresh: record("refresh"),
  stopLoading: record("stopLoading"),
  zoomIn: record("zoomIn"),
  zoomOut: record("zoomOut"),
  resetZoom: record("resetZoom"),
  setZoomFactor: record("setZoomFactor"),
  hardReload: record("hardReload"),
  setAudioMuted: record("setAudioMuted"),
  openDevTools: record("openDevTools"),
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: Listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
  onOpenLink: () => () => undefined,
  recording: {
    onInput: () => () => undefined,
    onPrivate: () => () => undefined,
  },
  onAgentTab: (listener: AgentTabListener) => {
    agentTabListeners.add(listener);
    return () => agentTabListeners.delete(listener);
  },
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({ platform: "darwin", preview: fakePreview });


const localMachine = vi.hoisted(() => ({ name: "mac-studio" as string | null }));
vi.mock("./localMachineName", () => ({ useLocalMachineName: () => localMachine.name }));

const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost } = await import("./Goat2BrowserHost");
const { HostProvider } = await import("../../../../host/HostProvider");

const THREAD = "p3-11-engine-thread";
const ref = rightPanelThreadRef(THREAD);
const FALLBACK: EngineChoice = {
  device: "mac-studio",
  engine: "builtin",
  reason: "Aside was requested but is not ready, so this tab opened in GOAT browser (see attempts)",
  attempts: [
    { engine: "aside", ok: false, reason: "not signed in: Sign in to Aside (Settings > Account > Devices, or run aside login) on this machine" },
    { engine: "builtin", ok: true },
  ],
};
const lines = [
  {
    seq: 1,
    at: "2026-12-09T00:00:00Z",
    type: "item.completed",
    runId: "run-1",
    engineLocator: null,
    item: {
      id: "cell-1",
      threadId: THREAD,
      runId: "run-1",
      ordinal: 0,
      status: "completed",
      updatedAt: "2026-12-09T00:00:00Z",
      type: "screen_cell",
      cellStatus: "completed",
      action: "open",
      engine: "builtin",
      engineChoice: FALLBACK,
      durationMs: 10,
      images: [],
    },
  },
];
const snapshot = {
  connection: "open",
  everConnected: true,
  disconnectCount: 0,
  intentionallyClosed: false,
  demo: null,
  outbox: [],
  state: {
    cardsSubId: null,
    cardsCaughtUp: true,
    cardCursor: null,
    cards: {},
    bots: {},
    threads: {
      [THREAD]: {
        threadId: THREAD,
        subId: "sub-1",
        caughtUp: true,
        cursor: null,
        lines,
        hasOlder: false,
        pageReqId: null,
        streaming: {},
        streamKinds: {},
        running: {},
        resetCount: 0,
        usage: null,
        checkpointFold: null,
      },
    },
    toolOutput: {},
  },
};
// The panel reads the snapshot; anything else it asks the host answers nothing: a no-op unsubscribe that is
// also a promise of an empty answer.
const noop = () => {
  const empty = Promise.resolve({});
  return Object.assign(() => undefined, { then: empty.then.bind(empty), catch: empty.catch.bind(empty) });
};
const client = new Proxy(
  { subscribe: () => () => undefined, getSnapshot: () => snapshot, setDocumentHidden: () => undefined },
  { get: (target, key) => (key in target ? target[key as keyof typeof target] : noop) },
);

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
});

it("shows the host's fallback on the GOAT browser address row with its reason and attempts", async () => {
  useRightPanelStore.getState().openBrowser(ref, null);
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:900px;height:420px";
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    root.unmount();
    row.remove();
  });
  root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}>
      <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <Goat2BrowserHost />
        <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/p3-11" container={row} onAsk={undefined} />
      </V1Boundary>
    </HostProvider>,
  );
  await expect.poll(() => document.querySelector("[data-preview-url-input]"), { timeout: 5000 }).not.toBeNull();
  await expect.poll(() => document.querySelector('[data-browser-engine-pill="builtin"]')).not.toBeNull();
  const pill = document.querySelector<HTMLButtonElement>('[data-browser-engine-pill="builtin"]')!;
  expect(pill.getAttribute("aria-label")).toBe("GOAT browser · mac-studio");
  pill.click();
  await expect.poll(() => document.querySelector("[data-browser-engine-popover]")?.textContent ?? "").toContain("Aside was requested");
  const popover = document.querySelector("[data-browser-engine-popover]")!.textContent ?? "";
  expect(popover).toContain("Aside · not signed in");
  await page.screenshot({ path: "../../../../../.vitest/p3-11-engine-pill-fallback.png" });
});

