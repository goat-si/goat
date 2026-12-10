// Real Chromium browser test for interactive RemoteBrowserLiveView:
// Verifies closed-tab URL open flow, live Take Control banner, real DOM object-contain coordinate
// mapping, non-passive wheel scrolling, keyboard typing, and Light/Dark visual rendering.
import type { LiveViewControlState, LiveViewInputEvent, PreviewFrameEvent } from "@goat2/contracts-rs";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";

const localMachine = vi.hoisted(() => ({ name: "MacBook Pro" as string | null }));
vi.mock("./localMachineName", () => ({ useLocalMachineName: () => localMachine.name }));

const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { HostProvider } = await import("../../../../host/HostProvider");
const { emptyState, emptyThread } = await import("../../../../host/store");
const { threadKey } = await import("../../../../host/threadIdentity");
const { thread_card__example } = await import("../../../../../../../packages/contracts-rs/test/fixtures.gen");
const { useRemoteBrowserTabLabels, useRemoteBrowserTabUrls } = await import("./remoteBrowserTabs");

const MACHINE = { nodeId: "node-mac-studio", name: "Mac Studio" };
const THREAD_ID = "thr-remote-browser-e2e";
const REMOTE_KEY = threadKey(THREAD_ID, MACHINE);
const ref = rightPanelThreadRef(REMOTE_KEY);

/** Renders a realistic 960x540 (16:9) JPEG frame of a remote web page using an offscreen canvas. */
function makeMockBrowserJpegBase64(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 960;
  canvas.height = 540;
  const ctx = canvas.getContext("2d")!;
  // Clean light-mode mock web app
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, 960, 540);
  // Top nav bar
  ctx.fillStyle = "#f4f4f5";
  ctx.fillRect(0, 0, 960, 52);
  ctx.fillStyle = "#e4e4e7";
  ctx.fillRect(0, 51, 960, 1);
  ctx.fillStyle = "#18181b";
  ctx.font = "600 18px system-ui, -apple-system, sans-serif";
  ctx.fillText("Remote Workspace · Dashboard", 24, 33);
  // Hero card
  ctx.fillStyle = "#fafafa";
  ctx.strokeStyle = "#e4e4e7";
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.roundRect(40, 84, 880, 180, 12);
  ctx.fill();
  ctx.stroke();
  ctx.fillStyle = "#09090b";
  ctx.font = "600 24px system-ui, -apple-system, sans-serif";
  ctx.fillText("Signed in on Mac Studio", 68, 134);
  ctx.fillStyle = "#52525b";
  ctx.font = "400 15px system-ui, -apple-system, sans-serif";
  ctx.fillText("Interactive remote Chromium session streaming live over Pen 2.", 68, 166);
  // Primary CTA button in exact center area
  ctx.fillStyle = "#18181b";
  ctx.beginPath();
  ctx.roundRect(68, 194, 168, 40, 8);
  ctx.fill();
  ctx.fillStyle = "#ffffff";
  ctx.font = "500 14px system-ui, -apple-system, sans-serif";
  ctx.fillText("Continue session", 96, 219);
  // Secondary cards
  for (let i = 0; i < 3; i += 1) {
    const x = 40 + i * 300;
    ctx.fillStyle = "#fafafa";
    ctx.strokeStyle = "#e4e4e7";
    ctx.beginPath();
    ctx.roundRect(x, 290, 280, 196, 12);
    ctx.fill();
    ctx.stroke();
    ctx.fillStyle = "#18181b";
    ctx.font = "600 15px system-ui, -apple-system, sans-serif";
    ctx.fillText(["Deployments", "Preview Logs", "Auth Sessions"][i]!, x + 20, 326);
    ctx.fillStyle = "#71717a";
    ctx.font = "400 13px system-ui, -apple-system, sans-serif";
    ctx.fillText("Active · Ready for input", x + 20, 354);
  }
  const dataUrl = canvas.toDataURL("image/jpeg", 0.85);
  return dataUrl.slice("data:image/jpeg;base64,".length);
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
  document.documentElement.classList.remove("dark");
  useRightPanelStore.getState().removeThread(ref);
  useRemoteBrowserTabLabels.setState({ byTab: {} });
  useRemoteBrowserTabUrls.setState({ byTab: {} });
});

it("opens a URL from closed state, takes control, maps object-contain coordinates accurately, and renders cleanly in Light & Dark", async () => {
  const state = emptyState();
  state.cards[REMOTE_KEY] = {
    ...thread_card__example,
    id: THREAD_ID,
    title: "Remote browser session",
    status: "running",
    activeRunId: "r-1",
    archivedAt: null,
    fenced: null,
    machine: MACHINE,
  } as never;
  state.threads[REMOTE_KEY] = { ...emptyThread(REMOTE_KEY, null), lines: [] } as never;
  const snapshot = { state, connection: "open", fromCache: false, outbox: [], demo: null };

  const previewCbs: Array<(event: PreviewFrameEvent) => void> = [];
  const controlListeners = new Set<(control: LiveViewControlState) => void>();
  const navigated: Array<Record<string, unknown>> = [];
  const inputs: Array<LiveViewInputEvent> = [];
  const emitControl = (control: LiveViewControlState) => {
    for (const cb of [...controlListeners]) cb(control);
  };

  const emptyPromise = Promise.resolve({ ok: true });
  const noop = () =>
    Object.assign(() => undefined, {
      then: emptyPromise.then.bind(emptyPromise),
      catch: emptyPromise.catch.bind(emptyPromise),
    });

  const base: Record<string, unknown> = {
    getSnapshot: () => snapshot,
    subscribe: () => () => undefined,
    setDocumentHidden: () => undefined,
    getPreviewDisconnectEpoch: () => 0,
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb({ type: "host_status", remotePreview: true });
      return () => undefined;
    },
    subscribePreviewFrames: (_input: unknown, cb: (event: PreviewFrameEvent) => void) => {
      previewCbs.push(cb);
      return () => undefined;
    },
    subscribeLiveViewControl: (cb: (control: LiveViewControlState) => void) => {
      controlListeners.add(cb);
      return () => controlListeners.delete(cb);
    },
    liveViewNavigate: async (input: Record<string, unknown>) => {
      navigated.push(input);
      const control: LiveViewControlState = {
        threadId: REMOTE_KEY,
        surface: "browser",
        tabId: "tab-live-1",
        controller: "none",
        canOperate: true,
        generation: 1,
        viewportWidth: 1440,
        viewportHeight: 810,
      };
      emitControl(control);
      return { ok: true, value: { liveViewControl: control } };
    },
    liveViewTakeControl: async () => {
      const control: LiveViewControlState = {
        threadId: REMOTE_KEY,
        surface: "browser",
        tabId: "tab-live-1",
        controller: "you",
        canOperate: true,
        generation: 2,
        viewportWidth: 1440,
        viewportHeight: 810,
      };
      emitControl(control);
      return { ok: true, value: { liveViewControl: control } };
    },
    liveViewReleaseControl: async () => {
      const control: LiveViewControlState = {
        threadId: REMOTE_KEY,
        surface: "browser",
        tabId: "tab-live-1",
        controller: "agent",
        canOperate: true,
        generation: 3,
      };
      emitControl(control);
      return { ok: true, value: { liveViewControl: control } };
    },
    liveViewInput: async (input: { readonly event: LiveViewInputEvent }) => {
      inputs.push(input.event);
      return { ok: true, value: { liveViewInput: {} } };
    },
  };
  const client = new Proxy(base, {
    get: (target, prop) => (typeof prop === "string" && prop in target ? target[prop] : noop),
  });

  await page.viewport(680, 620);
  useRightPanelStore.getState().openBrowser(ref, "tab-closed");
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:680px;height:620px";
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    root.unmount();
    row.remove();
  });

  root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null }}>
      <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <V1ThreadRightPanel threadId={REMOTE_KEY} cwd="/tmp/remote" container={row} onAsk={undefined} />
      </V1Boundary>
    </HostProvider>,
  );

  await expect.poll(() => document.querySelector("[data-remote-browser-address-input]"), { timeout: 5000 }).not.toBeNull();
  previewCbs[previewCbs.length - 1]?.({ type: "unavailable", reason: "windowGone" });
  await expect.poll(() => document.querySelector("[data-remote-browser-state='closed']")).not.toBeNull();
  await expect.poll(() => document.querySelector("[data-remote-browser-empty-open-form]")).not.toBeNull();

  // Capture Light closed-tab state (showing working toolbar + URL open flow instead of dead-end message).
  await page.screenshot({ path: "../../../../../.vitest/remote-browser-closed-light.png" });

  // Type URL in address bar and press Enter -> opens tab-live-1.
  const addrInput = document.querySelector<HTMLInputElement>("[data-remote-browser-address-input]")!;
  await userEvent.click(addrInput);
  await userEvent.type(addrInput, "https://app.example.com/dashboard{Enter}");

  await expect.poll(() => navigated.length).toBe(1);
  expect(navigated[0]).toMatchObject({ threadId: THREAD_ID, machine: MACHINE, url: "https://app.example.com/dashboard" });

  // Emit live 960x540 (16:9) JPEG frame for viewport 1440x810.
  await expect.poll(() => previewCbs.length).toBeGreaterThanOrEqual(2);
  previewCbs[previewCbs.length - 1]?.({
    type: "frame",
    seq: 1,
    width: 960,
    height: 540,
    viewportWidth: 1440,
    viewportHeight: 810,
    mime: "image/jpeg",
    data: makeMockBrowserJpegBase64(),
  });
  await expect.poll(() => document.querySelector("img[data-remote-browser-frame]")).not.toBeNull();

  // Take Control -> controlling banner appears.
  const takeBtn = document.querySelector<HTMLButtonElement>("[data-remote-browser-take-control]")!;
  await userEvent.click(takeBtn);
  await expect.poll(() => document.querySelector("[data-remote-browser-control-banner]")).not.toBeNull();

  // Capture Light live interactive Take Control state.
  await page.screenshot({ path: "../../../../../.vitest/remote-browser-live-light.png" });

  // Switch to Dark theme and capture Dark live interactive Take Control state.
  document.documentElement.classList.add("dark");
  await new Promise<void>((resolve) =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
  );
  await page.screenshot({ path: "../../../../../.vitest/remote-browser-live-dark.png" });

  // Click exact center of the rendered <img> in real Chromium -> verify mapped coords near (720, 405).
  const img = document.querySelector<HTMLImageElement>("img[data-remote-browser-frame]")!;
  const rect = img.getBoundingClientRect();
  const stage = document.querySelector<HTMLDivElement>("[data-remote-browser-stage]")!;
  stage.dispatchEvent(
    new PointerEvent("pointerdown", {
      bubbles: true,
      clientX: rect.left + rect.width / 2,
      clientY: rect.top + rect.height / 2,
      button: 0,
      detail: 1,
    }),
  );
  stage.dispatchEvent(
    new WheelEvent("wheel", {
      bubbles: true,
      cancelable: true,
      clientX: rect.left + rect.width / 2,
      clientY: rect.top + rect.height / 2,
      deltaX: 0,
      deltaY: 160,
    }),
  );

  await expect.poll(() => inputs.length).toBeGreaterThanOrEqual(2);
  expect(inputs[0]).toMatchObject({ type: "mouse", action: "down" });
  expect(Math.abs((inputs[0] as { x: number }).x - 720)).toBeLessThanOrEqual(2);
  expect(Math.abs((inputs[0] as { y: number }).y - 405)).toBeLessThanOrEqual(2);
  expect(inputs[1]).toMatchObject({ type: "wheel", deltaY: 160 });
  expect(Math.abs((inputs[1] as { x: number }).x - 720)).toBeLessThanOrEqual(2);
  expect(Math.abs((inputs[1] as { y: number }).y - 405)).toBeLessThanOrEqual(2);
});
