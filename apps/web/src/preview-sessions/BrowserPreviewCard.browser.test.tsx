// The browser card in a thread conversation shows the agent's live tab (owner report 2026-12-05: it stayed blank).
// discipline-allow: test-bloat-ratio covers NativeBrowserPicture.tsx, agentCardsPlacement.ts and PreviewSessionStackSurface.tsx, whose layout exists only in a browser
// In Chromium with a fake window.goat2Desktop.preview (the shared contract with apps/desktop): the real started-thread
// canvas with its Details card pinned and tall, the real Goat2BrowserHost hosting the agent's tab, the right panel
// closed. The guest page is a canvas inside the hosted <webview> that paints fake, changing frames; a person must see
// those pixels inside a card that is on screen, the card must step aside for the right panel and come back, and a
// Details card that fills the column must not squeeze the card to nothing.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";

type AgentTabListener = (request: { action: "open"; threadKey: string; tabId: string; url: string } | { action: "close"; threadKey: string; tabId: string }) => void;
const agentTabListeners = new Set<AgentTabListener>();
type StateListener = (tabId: string, state: unknown) => void;
const stateListeners = new Set<StateListener>();
const noop = async () => undefined;
const fakePreview = Object.freeze({
  setForwardedShortcuts: noop, createTab: noop, closeTab: noop, registerWebview: noop, navigate: noop, goBack: noop, goForward: noop,
  refresh: noop, stopLoading: noop, zoomIn: noop, zoomOut: noop, resetZoom: noop, setZoomFactor: noop, hardReload: noop,
  setAudioMuted: noop, openDevTools: noop,
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: StateListener) => { stateListeners.add(listener); return () => stateListeners.delete(listener); },
  onOpenLink: () => () => undefined,
  recording: { onInput: () => () => undefined, onPrivate: () => () => undefined },
  onAgentTab: (listener: AgentTabListener) => { agentTabListeners.add(listener); return () => agentTabListeners.delete(listener); },
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({ platform: "darwin", preview: fakePreview });

/** The desktop reports who drives the tab: "human" while a person's input is recent, "none" 750 ms after it (its
 * "agent" claim goes to the host's automation listeners, never to this window). */
function reportController(runtimeTabId: string, controller: "human" | "none") {
  for (const listener of stateListeners)
    listener(runtimeTabId, {
      tabId: runtimeTabId, webContentsId: 7, navStatus: { kind: "Success", url: "https://agent.test/", title: "Agent" },
      canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false,
      audible: false, controller, capturing: false, updatedAt: new Date().toISOString(),
    });
}

// Loaded after the fake bridge exists: the bridge seam reads window.goat2Desktop.preview once.
const { HostClient } = await import("../host/client.ts");
const { FakeHost, item, line } = await import("../host/fakeHost.ts");
const { demoWorld } = await import("../host/demoWorld.ts");
const { HostProvider } = await import("../host/HostProvider.tsx");
const { memoryStorage } = await import("../host/outbox.ts");
const { useRightPanelStore } = await import("../rightPanelStore");
const { acquireBrowserSurface } = await import("../browser/browserSurfaceStore");
const { V1Boundary } = await import("../V1Boundary");
const { rightPanelThreadRef, toggleThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost, goat2RuntimeTabId } = await import("../browser/Goat2BrowserHost");
const { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } = await import("../details/V1ThreadDetailsPopover");
const { usePreviewSessionStack } = await import("./previewSessionStackStore");
const { PreviewSessionCards } = await import("./PreviewSessionStack.tsx");

const cleanups: Array<() => void> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  localStorage.clear();
  sessionStorage.clear();
  // Each test starts as a freshly loaded window: no holds, no evidence (personHold.ts).
  await import("../browser/personHold").then((module) => module.reloadPersonHoldsForTests(), () => undefined);
});

/** A 1x1 PNG: the screenshot a goat_screen_run cell gave the model. */
const SHOT_PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";

type MountOptions = {
  height?: number;
  detailsHeight?: number;
  screenRunTab?: string;
  second?: boolean;
  agentActs?: boolean;
};

/**
 * One local thread with an active run, served by the demo host; with `screenRunTab`, a goat_screen_run call on a tab
 * labelled so, completed now with a screenshot (a browser card with an image and no tab id), and with `second`, a second
 * local thread with an active run.
 */
function world(options: MountOptions) {
  const base = demoWorld();
  const local = Object.keys(base.threads).filter((key) => !base.threads[key]!.card.machine && !base.threads[key]!.card.archivedAt);
  const id = local[0]!;
  const activate = (key: string, runId: string) => {
    const thread = base.threads[key]!;
    thread.card = { ...thread.card, activeRunId: runId, status: "running", archivedAt: null, fenced: null, machine: null } as unknown as typeof thread.card;
  };
  activate(id, "run-browser");
  const otherId = options.second ? local[1]! : null;
  if (otherId) activate(otherId, "run-other");
  if (options.screenRunTab) {
    const thread = base.threads[id]!;
    const now = new Date().toISOString();
    const seq = (thread.lines.at(-1)?.seq ?? 0) + 1;
    const image = { attachmentId: "shot", mimeType: "image/png", width: 1, height: 1, byteLen: 70 };
    const call = item(id, "run-browser", "call-shot", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "tab", label: options.screenRunTab }] } } });
    const cell = item(id, "run-browser", "cell-shot", now, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
    thread.lines.push(line(seq, now, { type: "item.completed", runId: "run-browser", engineLocator: null, item: call }), line(seq + 1, now, { type: "item.completed", runId: "run-browser", engineLocator: null, item: cell }));
    thread.assets = { ...thread.assets, shot: { mime: "image/png", body: `data:image/png;base64,${SHOT_PNG}` } };
  }
  return { base, id, otherId };
}

function openAgentTab(threadKey: string, tabId = "agent-tab", url = "https://agent.test/") {
  for (const listener of agentTabListeners) {
    listener({ action: "open", threadKey, tabId, url });
  }
}

async function mount(options: MountOptions = {}) {
  const { height = 900, detailsHeight = 120 } = options;
  await page.viewport(1600, height);
  const { base, id, otherId } = world(options);
  const fake = new FakeHost(base, { runStepMs: 60_000 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const card = base.threads[id]!.card;
  const ref = rightPanelThreadRef(id);
  // The timeline of the thread on screen, a placeholder below, subscribes to it: the host reports tab owners only to subscribers.
  const unwatch = client.watchThread(id);
  useRightPanelStore.getState().setThreadPanelOpen(ref, "inline", true);
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {} });
  const box = document.createElement("div");
  box.style.cssText = "display:flex;flex-direction:column;height:100dvh;width:100%";
  document.body.append(box);
  const root = createRoot(box);
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
      <V1Boundary style={{ display: "contents" }}><Goat2BrowserHost /></V1Boundary>
      <div data-chat-column="" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, position: "relative" }}>
        <V1StartedThreadDetailsProvider>
          <div data-chat-header="" style={{ alignItems: "center", display: "flex", flexShrink: 0, height: 40, justifyContent: "flex-end", paddingRight: 13 }}>
            <V1ThreadDetailsPopover threadId={id} card={card} cards={{ [id]: card }} />
          </div>
          <V1StartedThreadCanvas threadId={id} card={card} cards={{ [id]: card }} agents={<div data-thread-relationships-panel="" style={{ height: detailsHeight }}>Agents slot</div>}>
            <div style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}>
              <div style={{ flex: 1 }}>Timeline</div>
              <div data-chat-composer-area="" style={{ height: 80 }}><div data-chat-composer-stack="" style={{ height: 80, margin: "0 auto", maxWidth: 700 }}>Composer</div></div>
            </div>
          </V1StartedThreadCanvas>
        </V1StartedThreadDetailsProvider>
      </div>
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    unwatch();
    box.remove();
    client.close();
    useRightPanelStore.getState().removeThread(ref);
  });
  await expect.poll(() => document.querySelector("[data-thread-details-card]")).not.toBeNull();
  await expect.poll(() => client.getSnapshot().state.cards[id]?.activeRunId).toBe("run-browser");
  // The agent opens a browser tab for this thread; the desktop asks the app to host it.
  const threadKey = `${ref.environmentId}:${ref.threadId}`;
  openAgentTab(threadKey);
  const runtimeTabId = goat2RuntimeTabId(ref, "agent-tab");
  const webview = () => document.querySelector<HTMLElement>(`webview[data-preview-tab="${CSS.escape(runtimeTabId)}"]`);
  await expect.poll(webview).not.toBeNull();
  // The guest page: a canvas filling the webview, painting the frame the test chooses.
  const frame = document.createElement("canvas");
  frame.width = 64; frame.height = 40;
  frame.style.cssText = "position:absolute;inset:0;width:100%;height:100%";
  webview()!.append(frame);
  const paint = (rgb: readonly [number, number, number]) => {
    const context = frame.getContext("2d")!;
    context.fillStyle = `rgb(${rgb.join(",")})`;
    context.fillRect(0, 0, frame.width, frame.height);
  };
  // The agent drives its tab (personHold.ts: a card shows a page only once this window has seen the agent act on it).
  if (options.agentActs !== false) {
    fake.emitBrowserTabOwner(id, runtimeTabId, "agent");
  }
  const send = (value: unknown) => (fake as unknown as { emit: (value: unknown) => void }).emit(value);
  return { id, otherId, ref, paint, frame, webview, runtimeTabId, fake, client, threadKey, send };
}

const overlayControl = (label: string) =>
  document.querySelector<HTMLElement>(`[data-agent-card-overlay] [aria-label="${label}"]`);
const article = () => document.querySelector<HTMLElement>('aside[aria-label] article[aria-label^="agent.test"]');
const picture = () => [...(article()?.querySelectorAll<HTMLElement>("div") ?? [])].find((element) => element.className.includes("aspect-[16/10]")) ?? null;

/** The colour a person sees at the middle of an element, from a real screenshot of the page. */
async function pixelAtCenter(element: HTMLElement): Promise<[number, number, number]> {
  const base64 = await page.screenshot({ element, save: false });
  const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${base64}`)).blob());
  const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
  const context = canvas.getContext("2d")!;
  context.drawImage(bitmap, 0, 0);
  const [r, g, b] = context.getImageData(Math.floor(bitmap.width / 2), Math.floor(bitmap.height / 2), 1, 1).data;
  return [r!, g!, b!];
}

const near = (actual: readonly number[], expected: readonly number[]) => actual.every((value, index) => Math.abs(value - expected[index]!) <= 12);

it("shows the card after a host owner replay without a cursor action", async () => {
  const { id, frame, runtimeTabId, send, client } = await mount({ agentActs: false });
  await expect.poll(article).not.toBeNull();
  // BD-211-R1: no fail-closed ownership mask while the host's owners replay.
  expect(masked()).toBe(false);
  const subId = client.getSnapshot().state.threads[id]?.subId;
  expect(subId).toBeTruthy();
  send({ type: "browser_tab_owner", subId, threadId: id, tabId: runtimeTabId, generation: 1, owner: "agent", sequence: 1 });
  send({ type: "browser_tab_owners_caught_up", subId, threadId: id });
  await expect.poll(middleOfPicture).toBe(frame);
});

/** What live surface is visible at the middle of the card's picture (under the transparent BD-212 shield). */
function middleOfPicture() {
  const well = picture();
  if (!well) return null;
  const rect = well.getBoundingClientRect();
  return document
    .elementsFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)
    .find((el) => !el.hasAttribute("data-agent-card-shield")) ?? null;
}

function onScreen(rect: DOMRect) {
  return rect.width > 0 && rect.height > 0 && rect.top >= 0 && rect.left >= 0 && rect.bottom <= window.innerHeight + 0.5 && rect.right <= window.innerWidth + 0.5;
}

it("shows the agent's live browser tab in the card beside Details, with the right panel closed", async () => {
  const { paint, frame } = await mount();
  await expect.poll(article).not.toBeNull();
  const well = picture()!;
  await expect.poll(() => well.getBoundingClientRect().height).toBeGreaterThan(100);
  expect(onScreen(article()!.getBoundingClientRect())).toBe(true);
  const details = document.querySelector<HTMLElement>("[data-thread-details-card]")!.getBoundingClientRect();
  const box = article()!.getBoundingClientRect();
  expect(box.bottom <= details.top || box.top >= details.bottom || box.right <= details.left || box.left >= details.right).toBe(true);
  // The transparent BD-212 shield intercepts pointer/wheel events over the hosted tab while the live canvas stays directly beneath it.
  await expect.poll(middleOfPicture).toBe(frame);
  const wellRect = well.getBoundingClientRect();
  expect(document.elementFromPoint(wellRect.left + wellRect.width / 2, wellRect.top + wellRect.height / 2)?.hasAttribute("data-agent-card-shield")).toBe(true);
  paint([220, 30, 30]);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [220, 30, 30]))).toBe(true);
  paint([30, 60, 220]);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [30, 60, 220]))).toBe(true);
  // Stop and Expand stay on top of the live tab, where a person can press them.
  for (const label of ["Stop", "Expand"]) {
    const control = overlayControl(label);
    expect(control).not.toBeNull();
    const rect = control!.getBoundingClientRect();
    expect(document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)?.closest("button")).toBe(control);
  }
  await page.screenshot({ path: "../../../.vitest/browser-preview-card-desktop.png" });
});

it("steps aside while the right panel is open and shows the live tab again when it closes", async () => {
  const { id, paint, frame } = await mount();
  await expect.poll(article).not.toBeNull();
  paint([40, 180, 60]);
  const stack = () => document.querySelector<HTMLElement>("[data-agent-screen-stack-position]");
  toggleThreadRightPanel(id);
  await expect.poll(() => stack()?.hidden).toBe(true);
  toggleThreadRightPanel(id);
  await expect.poll(() => stack()?.hidden).toBe(false);
  const well = picture()!;
  await expect.poll(middleOfPicture).toBe(frame);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [40, 180, 60]))).toBe(true);
});

it("keeps the card visible and bounded when a tall Details card leaves no room under it", async () => {
  const { paint, frame } = await mount({ height: 640, detailsHeight: 2000 });
  await expect.poll(article).not.toBeNull();
  const details = () => document.querySelector<HTMLElement>("[data-thread-details-card]")!.getBoundingClientRect();
  // The Details card reaches the bottom of the window: less room under it than a card needs.
  await expect.poll(() => window.innerHeight - details().bottom).toBeLessThan(160);
  const well = picture()!;
  await expect.poll(() => well.getBoundingClientRect().height).toBeGreaterThan(100);
  const box = article()!.getBoundingClientRect();
  expect(onScreen(box)).toBe(true);
  expect(box.bottom <= details().top || box.top >= details().bottom || box.right <= details().left || box.left >= details().right).toBe(true);
  await expect.poll(middleOfPicture).toBe(frame);
  paint([200, 160, 20]);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [200, 160, 20]))).toBe(true);
  await page.screenshot({ path: "../../../.vitest/browser-preview-card-tall-details.png" });
});

/** The mask a browser card shows, by its reason, or null. */
const maskOf = (card: HTMLElement | null) => card?.querySelector<HTMLElement>("[data-browser-card-mask]")?.dataset.browserCardMask ?? null;
const shotCard = () => document.querySelector<HTMLElement>('aside[aria-label] article[aria-label^="shot.test"]');
const articleMask = () => maskOf(article());
const shotMask = () => maskOf(shotCard());
const masked = () => articleMask() !== null || article()?.textContent?.includes("A person is in control") === true;

it.each(["working", "stopped"] as const)("never shows a screen-run image in a %s hosted browser card", async (status) => {
  const { id, fake, client, runtimeTabId } = await mount();
  // The right panel holds the webview through a non-passive surface lease.
  const panel = acquireBrowserSurface(runtimeTabId);
  panel.present({ x: 0, y: 0, width: 300, height: 200 }, true);
  const box = document.createElement("div");
  box.style.cssText = "position:fixed;left:0;top:-2000px;width:300px;height:200px";
  document.body.append(box);
  const root = createRoot(box);
  const card = { id: "fallback-test", threadId: id, tabId: "agent-tab", target: "fallback.test", thread: "Browse", status: "working" as const, kind: "browser" as const, image: `data:image/png;base64,${SHOT_PNG}` };
  const render = (status: "working" | "stopped") => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}><V1Boundary><PreviewSessionCards cards={[{ ...card, status }]} stopped={false} onStop={() => undefined} onTakeOver={() => undefined} onResume={() => undefined} /></V1Boundary></HostProvider>);
  cleanups.unshift(() => { root.unmount(); panel.release(); box.remove(); });
  render(status);
  fake.emitBrowserTabOwner(id, goat2RuntimeTabId(rightPanelThreadRef(id), "agent-tab"), "agent");
  if (status === "working") await expect.poll(() => ({ native: box.querySelector<HTMLElement>('[data-native-browser-picture]')?.dataset.nativeBrowserPicture ?? null, mask: maskOf(box.querySelector("article")), text: box.textContent })).toMatchObject({ native: "fallback", mask: null });
  else await expect.poll(() => box.querySelector("article")).not.toBeNull();
  await expect.poll(() => maskOf(box.querySelector("article"))).toBeNull();
  expect(box.querySelector("img")).toBeNull();
});

async function mountLive(options?: MountOptions) {
  const mounted = await mount(options);
  await expect.poll(middleOfPicture).toBe(mounted.frame);
  return mounted;
}

it("shows an expanded hosted card for human input before a host takeover arrives", async () => {
  const { frame, runtimeTabId } = await mountLive();
  await userEvent.click(overlayControl("Expand")!);
  reportController(runtimeTabId, "human");
  await expect.poll(articleMask).toBeNull();
  expect(middleOfPicture()).toBe(frame);
  reportController(runtimeTabId, "none");
});

async function secondWindow(fake: InstanceType<typeof FakeHost>, kind: "hosted" | "screenshot") {
  const iframe = document.createElement("iframe");
  document.body.append(iframe);
  const child = iframe.contentWindow!;
  if (kind === "hosted") {
    (child as unknown as { goat2Desktop: unknown }).goat2Desktop = { platform: "darwin", preview: fakePreview };
  }
  const helper = await (child as Window & typeof globalThis).eval(
    "import('/src/preview-sessions/BrowserPreviewSecondWindow.test-helper.tsx')",
  ) as typeof import("./BrowserPreviewSecondWindow.test-helper.tsx");
  const other = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { iframe, helper, other };
}

it("keeps the second window's expanded hosted tab visible during human input", async () => {
  const { id, runtimeTabId, fake, threadKey } = await mountLive();
  const { iframe, helper, other } = await secondWindow(fake, "hosted");
  const unwatch = other.watchThread(id);
  const second = helper.mountSecondHostedWindow(id, other);
  cleanups.push(() => { unwatch(); second.close(); other.close(); iframe.remove(); });
  await expect.poll(() => agentTabListeners.size).toBeGreaterThan(1);
  openAgentTab(threadKey);
  const secondCard = () => iframe.contentDocument?.querySelector<HTMLElement>('article[aria-label^="second.test"]') ?? null;
  await expect.poll(() => iframe.contentDocument?.querySelector(`webview[data-preview-tab="${CSS.escape(runtimeTabId)}"]`) ?? null).not.toBeNull();
  await expect.poll(() => maskOf(secondCard())).toBeNull();
  const expand = () => iframe.contentDocument?.querySelector<HTMLElement>('[aria-label="Expand"]') ?? null;
  await expect.poll(expand).not.toBeNull();
  expand()!.click();
  await expect.poll(() => secondCard()?.getAttribute("data-expanded")).toBe("true");
  reportController(runtimeTabId, "human");
  await expect.poll(articleMask).toBeNull();
  await expect.poll(() => maskOf(secondCard())).toBeNull();
  reportController(runtimeTabId, "none");
});

it("keeps an expanded card visible for another window's person hold and unknown ownership", async () => {
  const { id, frame, runtimeTabId, fake } = await mountLive();
  await userEvent.click(overlayControl("Expand")!);
  fake.emitBrowserTabOwner(id, runtimeTabId, "person");
  await expect.poll(articleMask).toBeNull();
  expect(middleOfPicture()).toBe(frame);
  fake.emitBrowserTabOwner(id, runtimeTabId, "unknown");
  await expect.poll(articleMask).toBeNull();
  expect(middleOfPicture()).toBe(frame);
  reportController(runtimeTabId, "human");
  await expect.poll(articleMask).toBeNull();
  expect(middleOfPicture()).toBe(frame);
  reportController(runtimeTabId, "none");
});

it("shows a screenshot-only card from a partial owner inventory after restart", async () => {
  await mountLive({ height: 1400, detailsHeight: 40, screenRunTab: "shot.test" });
  await expect.poll(shotMask).toBeNull();
  expect(shotCard()?.querySelector("img")).not.toBeNull();
});

it("shows local human input while host claims change", async () => {
  const { id, frame, runtimeTabId, fake } = await mountLive();
  reportController(runtimeTabId, "human");
  await expect.poll(masked).toBe(false);
  fake.emitBrowserTabOwner(id, runtimeTabId, "person");
  await expect.poll(articleMask).toBeNull();
  // Unmasked, the hosted card's controls sit in its overlay above the webview (not inside the article).
  await userEvent.click(overlayControl("Expand")!);
  await expect.poll(articleMask).toBeNull();
  expect(middleOfPicture()).toBe(frame);
  reportController(runtimeTabId, "none");
  await expect.poll(articleMask).toBeNull();
  await userEvent.click(overlayControl("Collapse")!);
  await expect.poll(articleMask).toBeNull();
  fake.emitBrowserTabOwner(id, runtimeTabId, "agent");
  await expect.poll(middleOfPicture).toBe(frame);
});

it("keeps the second input episode visible when an earlier agent claim arrives late", async () => {
  const { id, frame, runtimeTabId, fake } = await mount();
  const { usePersonHeldBrowserTabs } = await import("../browser/personHold.ts");
  await expect.poll(middleOfPicture).toBe(frame);
  reportController(runtimeTabId, "human");
  fake.emitBrowserTabOwner(id, runtimeTabId, "person");
  await expect.poll(() => usePersonHeldBrowserTabs.getState().owners[runtimeTabId]?.sequence).toBe(2);
  reportController(runtimeTabId, "none");
  reportController(runtimeTabId, "human");
  reportController(runtimeTabId, "none");
  fake.emitBrowserTabOwner(id, runtimeTabId, "agent");
  await expect.poll(() => usePersonHeldBrowserTabs.getState().owners[runtimeTabId]?.sequence).toBe(3);
  expect(maskOf(article())).toBeNull();
  expect(middleOfPicture()).toBe(frame);
  fake.emitBrowserTabOwner(id, runtimeTabId, "person");
  await expect.poll(() => usePersonHeldBrowserTabs.getState().owners[runtimeTabId]?.sequence).toBe(4);
  fake.emitBrowserTabOwner(id, runtimeTabId, "agent");
  await expect.poll(middleOfPicture).toBe(frame);
});

it("does not release one tab when a different tab receives an agent owner", async () => {
  const { id, frame, runtimeTabId, fake } = await mountLive();
  fake.emitBrowserTabOwner(id, runtimeTabId, "person");
  await expect.poll(masked).toBe(false);
  fake.emitBrowserTabOwner(id, "other-tab", "agent");
  await expect.poll(articleMask).toBeNull();
  fake.emitBrowserTabOwner(id, runtimeTabId, "agent");
  await expect.poll(middleOfPicture).toBe(frame);
});

it("keeps screenshot-only cards visible through person, unknown, and close", async () => {
  const { id, runtimeTabId, fake } = await mountLive({ height: 1400, detailsHeight: 40, screenRunTab: "shot.test" });
  await expect.poll(shotMask).toBeNull();
  fake.emitBrowserTabOwner(id, "other-tab", "person");
  await expect.poll(shotMask).toBeNull();
  fake.emitBrowserTabOwner(id, "other-tab", "unknown");
  await expect.poll(shotMask).toBeNull();
  fake.emitBrowserTabOwner(id, "other-tab", "unknown", { closed: true });
  await expect.poll(shotMask).toBeNull();
  fake.emitBrowserTabOwner(id, runtimeTabId, "person");
  await expect.poll(shotMask).toBeNull();
});

it("removes ownership masking on disconnect and restores replay on reconnect", async () => {
  const { frame, fake, client } = await mountLive();
  fake.drop();
  await expect.poll(() => client.getSnapshot().connection).not.toBe("open");
  await expect.poll(articleMask).toBeNull();
  fake.reconnect();
  await expect.poll(() => client.getSnapshot().connection).toBe("open");
  await expect.poll(middleOfPicture).toBe(frame);
});

it("a second window's card follows the same host takeover and replay", async () => {
  const { id, runtimeTabId, fake } = await mountLive();
  const { iframe, helper, other } = await secondWindow(fake, "screenshot");
  const second = helper.mountSecondWindow(id, other);
  const off = other.subscribeBrowserOwners(second.noteBrowserOwner);
  const unwatch = other.watchThread(id);
  cleanups.push(() => { unwatch(); off(); other.close(); second.close(); iframe.remove(); });
  const secondCard = () => iframe.contentDocument?.querySelector<HTMLElement>("article") ?? null;
  await expect.poll(() => maskOf(secondCard())).toBeNull();
  fake.emitBrowserTabOwner(id, runtimeTabId, "person");
  await expect.poll(() => maskOf(secondCard())).toBeNull();
  await expect.poll(articleMask).toBeNull();
  // BD-211-R1: the second window's screenshot card stays visible through the person takeover.
  await expect.poll(() => secondCard()?.querySelector("img") ?? null).not.toBeNull();
});

it("a replay remains visible while owners arrive", async () => {
  const { id, frame, runtimeTabId, send, client } = await mount({
    height: 1400, detailsHeight: 40, agentActs: false, screenRunTab: "shot.test",
  });
  const subId = client.getSnapshot().state.threads[id]?.subId;
  send({ type: "thread_caught_up", subId, threadId: id, cursor: { epoch: "1", seq: 0 } });
  send({ type: "browser_tab_owner", subId, threadId: id, tabId: runtimeTabId, generation: 1, owner: "agent", sequence: 10 });
  await expect.poll(shotMask).toBeNull();
  await expect.poll(middleOfPicture).toBe(frame);
  send({ type: "browser_tab_owner", subId, threadId: id, tabId: "other", generation: 1, owner: "person", sequence: 11 });
  send({ type: "browser_tab_owners_caught_up", subId, threadId: id });
  await expect.poll(shotMask).toBeNull();
});

it("keeps a partly visible card live inside the stack, and an expanded card above the composer", async () => {
  const { threadKey, ref } = await mountLive({ height: 640, detailsHeight: 40 });
  await page.viewport(1300, 640);
  openAgentTab(threadKey, "second-tab", "https://agent.test/inputs");
  const secondId = goat2RuntimeTabId(ref, "second-tab");
  const secondView = () => document.querySelector<HTMLElement>(`webview[data-preview-tab="${CSS.escape(secondId)}"]`);
  await expect.poll(secondView).not.toBeNull();
  secondView()!.style.background = "rgb(20, 160, 90)";
  const stack = () => document.querySelector<HTMLElement>("[data-agent-cards-scroll]")!;
  const box = (selector: string) => document.querySelector<HTMLElement>(selector)!.getBoundingClientRect();
  const well = () => document.querySelector<HTMLElement>('article[aria-label^="agent.test, /inputs"] [data-native-browser-picture]')!.getBoundingClientRect();
  const surfaceAt = (x: number, y: number) => document.elementsFromPoint(x, y).some((element) => element === secondView() || element.closest("[data-agent-card-overlay]") !== null);
  const middle = () => well().left + well().width / 2;

  await expect.poll(() => well().top < stack().getBoundingClientRect().bottom - 20 && well().bottom > stack().getBoundingClientRect().bottom + 20).toBe(true);
  const edge = () => stack().getBoundingClientRect().bottom;
  await expect.poll(() => surfaceAt(middle(), (well().top + edge()) / 2)).toBe(true);
  expect(surfaceAt(middle(), edge() + 4)).toBe(false);
  await page.screenshot({ path: "../../../.vitest/browser-preview-card-partial.png" });

  await page.viewport(1300, 720);
  await userEvent.click(overlayControl("Expand")!);
  await expect.poll(() => article()?.dataset.expanded).toBe("true");
  const composer = box("[data-chat-composer-stack]");
  expect(article()!.getBoundingClientRect().left).toBeLessThan(composer.right);
  await expect.poll(edge).toBeLessThanOrEqual(composer.top);
  expect(article()!.getBoundingClientRect().bottom).toBeLessThanOrEqual(edge() + 1);
  expect(document.elementFromPoint(composer.right - 8, composer.top + 8)?.closest("[data-chat-composer-stack]")).not.toBeNull();

  stack().scrollTop = stack().scrollHeight;
  await expect.poll(() => surfaceAt(middle(), well().top + well().height / 2)).toBe(true);
  expect(well().bottom).toBeLessThanOrEqual(edge() + 1);
});
