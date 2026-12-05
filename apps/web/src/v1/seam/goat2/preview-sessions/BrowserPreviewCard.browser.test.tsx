// The browser card in a thread conversation shows the agent's live tab (owner report 2026-12-05: it stayed blank).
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
const { HostClient } = await import("../../../../host/client.ts");
const { FakeHost, item, line } = await import("../../../../host/fakeHost.ts");
const { demoWorld } = await import("../../../../host/demoWorld.ts");
const { HostProvider } = await import("../../../../host/HostProvider.tsx");
const { memoryStorage } = await import("../../../../host/outbox.ts");
const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const { rightPanelThreadRef, toggleThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost, goat2RuntimeTabId } = await import("../browser/Goat2BrowserHost");
const { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } = await import("../details/V1ThreadDetailsPopover");
const { usePreviewSessionStack } = await import("./previewSessionStackStore");

const cleanups: Array<() => void> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  localStorage.removeItem("goat2:browser-person-hold:v1");
  sessionStorage.removeItem("goat2:browser-person-hold:v1");
  // The browser host unmounts before its thread's panel closes here, so a hold may outlive the test (in the app the
  // host lives as long as the window): start each test as a fresh window with nothing stored.
  await import("../browser/personHold").then((module) => module.reloadPersonHoldsForTests(), () => undefined);
});

/** A 1x1 PNG: the screenshot a goat_screen_run cell gave the model. */
const SHOT_PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";

/**
 * One local thread with an active run, served by the demo host; with `screenRunTab`, a goat_screen_run call on a tab
 * labelled so, completed now with a screenshot (a browser card with an image and no tab id), and with `second`, a second
 * local thread with an active run.
 */
function world(options: { readonly screenRunTab?: string; readonly second?: boolean } = {}) {
  const base = demoWorld();
  const local = Object.keys(base.threads).filter((key) => !base.threads[key]!.card.machine && !base.threads[key]!.card.archivedAt);
  const id = local[0]!;
  const activate = (key: string, runId: string) => {
    const thread = base.threads[key]!;
    thread.card = { ...thread.card, activeRunId: runId, status: "running", archivedAt: null, fenced: null, machine: null } as typeof thread.card;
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

async function mount(viewport: { width: number; height: number }, detailsHeight: number, options: { readonly screenRunTab?: string; readonly second?: boolean } = {}) {
  await page.viewport(viewport.width, viewport.height);
  const { base, id, otherId } = world(options);
  const fake = new FakeHost(base, { runStepMs: 60_000 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const card = base.threads[id]!.card;
  const ref = rightPanelThreadRef(id);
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
              <div style={{ height: 80 }}>Composer</div>
            </div>
          </V1StartedThreadCanvas>
        </V1StartedThreadDetailsProvider>
      </div>
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    box.remove();
    client.close();
    useRightPanelStore.getState().removeThread(ref);
  });
  await expect.poll(() => document.querySelector("[data-thread-details-card]")).not.toBeNull();
  await expect.poll(() => client.getSnapshot().state.cards[id]?.activeRunId).toBe("run-browser");
  // The agent opens a browser tab for this thread; the desktop asks the app to host it.
  const threadKey = `${ref.environmentId}:${ref.threadId}`;
  for (const listener of agentTabListeners) listener({ action: "open", threadKey, tabId: "agent-tab", url: "https://agent.test/" });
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
  return { id, otherId, ref, paint, frame, webview, runtimeTabId, fake, client, threadKey };
}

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

/** What is on top at the middle of the card's picture. */
function middleOfPicture() {
  const well = picture();
  if (!well) return null;
  const rect = well.getBoundingClientRect();
  return document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2);
}

function onScreen(rect: DOMRect) {
  return rect.width > 0 && rect.height > 0 && rect.top >= 0 && rect.left >= 0 && rect.bottom <= window.innerHeight + 0.5 && rect.right <= window.innerWidth + 0.5;
}

it("shows the agent's live browser tab in the card beside Details, with the right panel closed", async () => {
  const { paint, frame } = await mount({ width: 1600, height: 900 }, 120);
  await expect.poll(article).not.toBeNull();
  const well = picture()!;
  await expect.poll(() => well.getBoundingClientRect().height).toBeGreaterThan(100);
  expect(onScreen(article()!.getBoundingClientRect())).toBe(true);
  const details = document.querySelector<HTMLElement>("[data-thread-details-card]")!.getBoundingClientRect();
  const box = article()!.getBoundingClientRect();
  expect(box.bottom <= details.top || box.top >= details.bottom || box.right <= details.left || box.left >= details.right).toBe(true);
  // What is on top at the middle of the card's picture is the hosted tab itself.
  const middle = () => { const rect = well.getBoundingClientRect(); return document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2); };
  await expect.poll(middle).toBe(frame);
  paint([220, 30, 30]);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [220, 30, 30]))).toBe(true);
  paint([30, 60, 220]);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [30, 60, 220]))).toBe(true);
  // Stop and Expand stay on top of the live tab, where a person can press them.
  for (const label of ["Stop", "Expand"]) {
    const control = document.querySelector<HTMLElement>(`[data-agent-card-overlay] [aria-label="${label}"]`);
    expect(control).not.toBeNull();
    const rect = control!.getBoundingClientRect();
    expect(document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)?.closest("button")).toBe(control);
  }
  await page.screenshot({ path: "../../../../../../.vitest/browser-preview-card-desktop.png" });
});

it("steps aside while the right panel is open and shows the live tab again when it closes", async () => {
  const { id, paint, frame } = await mount({ width: 1600, height: 900 }, 120);
  await expect.poll(article).not.toBeNull();
  paint([40, 180, 60]);
  const stack = () => document.querySelector<HTMLElement>("[data-agent-screen-stack-position]");
  toggleThreadRightPanel(id);
  await expect.poll(() => stack()?.hidden).toBe(true);
  toggleThreadRightPanel(id);
  await expect.poll(() => stack()?.hidden).toBe(false);
  const well = picture()!;
  await expect.poll(() => { const rect = well.getBoundingClientRect(); return document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2); }).toBe(frame);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [40, 180, 60]))).toBe(true);
});

it("keeps the card visible and bounded when a tall Details card leaves no room under it", async () => {
  const { paint, frame } = await mount({ width: 1600, height: 640 }, 2000);
  await expect.poll(article).not.toBeNull();
  const details = () => document.querySelector<HTMLElement>("[data-thread-details-card]")!.getBoundingClientRect();
  // The Details card reaches the bottom of the window: less room under it than a card needs.
  await expect.poll(() => window.innerHeight - details().bottom).toBeLessThan(160);
  const well = picture()!;
  await expect.poll(() => well.getBoundingClientRect().height).toBeGreaterThan(100);
  const box = article()!.getBoundingClientRect();
  expect(onScreen(box)).toBe(true);
  expect(box.bottom <= details().top || box.top >= details().bottom || box.right <= details().left || box.left >= details().right).toBe(true);
  await expect.poll(() => { const rect = well.getBoundingClientRect(); return document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2); }).toBe(frame);
  paint([200, 160, 20]);
  await expect.poll(() => pixelAtCenter(well).then((rgb) => near(rgb, [200, 160, 20]))).toBe(true);
  await page.screenshot({ path: "../../../../../../.vitest/browser-preview-card-tall-details.png" });
});

/**
 * A host agent_cursor frame for a thread, served through HostClient. The host's tab cursor target id is the desktop's
 * runtime tab id (goat2-host-screen tabs.rs tab_cursor_ref).
 */
function emitCursor(fake: InstanceType<typeof FakeHost>, threadId: string, targetId: string, phase: "moving" | "acting" | "thinking" | "hidden", sequence: number, runId = "run-browser") {
  fake.emitAgentCursor(threadId, { identity: { environmentId: threadId, runId, turnId: "turn-1", targetId, generation: 1, sequence }, phase, point: { fx: 0.5, fy: 0.5 }, label: "GOAT" });
}

const masked = () => article()?.textContent?.includes("A person is in control") === true;
/** Lets frames and renders settle, then the card must still be masked. */
async function staysMasked(frame: HTMLCanvasElement) {
  await new Promise((resolve) => setTimeout(resolve, 400));
  expect(masked()).toBe(true);
  expect(middleOfPicture()).not.toBe(frame);
}

it("keeps a small card from showing the page once a person takes the tab, through idle time, until the agent acts on it again", async () => {
  const { id, frame, runtimeTabId, fake } = await mount({ width: 1600, height: 900 }, 120);
  const agentCursor = (phase: "moving" | "acting", sequence: number) => emitCursor(fake, id, runtimeTabId, phase, sequence);
  await expect.poll(article).not.toBeNull();
  await expect.poll(middleOfPicture).toBe(frame);
  reportController(runtimeTabId, "human");
  await expect.poll(() => article()?.textContent).toContain("A person is in control");
  await expect.poll(middleOfPicture).not.toBe(frame);
  // The agent's cursor moving while the person is still typing does not give the tab back (the desktop refuses it then).
  agentCursor("moving", 1);
  await new Promise((resolve) => setTimeout(resolve, 300));
  expect(article()?.textContent).toContain("A person is in control");
  // The desktop's input indicator drops back 750 ms after the person's last key; the tab is still theirs.
  reportController(runtimeTabId, "none");
  await new Promise((resolve) => setTimeout(resolve, 400));
  expect(article()?.textContent).toContain("A person is in control");
  expect(middleOfPicture()).not.toBe(frame);
  // The enlarged card is the person's own view and shows the page; shrinking it masks it again.
  await userEvent.click(article()!.querySelector<HTMLElement>('[aria-label="Expand"]')!);
  await expect.poll(middleOfPicture).toBe(frame);
  await userEvent.click(document.querySelector<HTMLElement>('[data-agent-card-overlay] [aria-label="Collapse"]')!);
  await expect.poll(() => article()?.textContent).toContain("A person is in control");
  await expect.poll(middleOfPicture).not.toBe(frame);
  // The agent acts on the tab again: the card shows the live page again.
  agentCursor("acting", 2);
  await expect.poll(middleOfPicture).toBe(frame);
  expect(article()?.textContent).not.toContain("A person is in control");
});


it("does not give the tab back for cursor updates on another tab or thread after the person's own-tab cursor", async () => {
  const { id, otherId, frame, runtimeTabId, fake, threadKey } = await mount({ width: 1600, height: 900 }, 120, { second: true });
  for (const listener of agentTabListeners) listener({ action: "open", threadKey, tabId: "other-tab", url: "https://other.test/" });
  const otherTab = goat2RuntimeTabId(rightPanelThreadRef(id), "other-tab");
  await expect.poll(middleOfPicture).toBe(frame);
  reportController(runtimeTabId, "human");
  await expect.poll(masked).toBe(true);
  // The agent's cursor on this tab moves while the person types (refused by the desktop then), then their input goes idle.
  emitCursor(fake, id, runtimeTabId, "moving", 1);
  reportController(runtimeTabId, "none");
  await staysMasked(frame);
  // Cursor updates for another tab of the thread and for another thread are not this tab's agent acting.
  emitCursor(fake, id, otherTab, "acting", 2);
  emitCursor(fake, otherId!, `["goat2-local","${otherId}",null,"agent-tab"]`, "acting", 3);
  emitCursor(fake, id, otherTab, "moving", 4);
  await staysMasked(frame);
  // This tab's agent acting after the hold gives it back.
  emitCursor(fake, id, runtimeTabId, "acting", 2);
  await expect.poll(middleOfPicture).toBe(frame);
});

it("does not give the tab back for a replayed cursor frame the window already had before the hold", async () => {
  const { id, frame, runtimeTabId, fake, client } = await mount({ width: 1600, height: 900 }, 120);
  emitCursor(fake, id, runtimeTabId, "acting", 5);
  await expect.poll(middleOfPicture).toBe(frame);
  reportController(runtimeTabId, "human");
  reportController(runtimeTabId, "none");
  await expect.poll(masked).toBe(true);
  // A reconnect clears this window's cursors and the host replays the latest snapshot of each live target: the same
  // frame, nothing the agent did after the hold.
  fake.drop();
  await expect.poll(() => client.getSnapshot().connection).not.toBe("open");
  fake.reconnect();
  await expect.poll(() => client.getSnapshot().connection).toBe("open");
  await new Promise((resolve) => setTimeout(resolve, 200));
  emitCursor(fake, id, runtimeTabId, "acting", 5);
  emitCursor(fake, id, runtimeTabId, "moving", 4);
  await staysMasked(frame);
  emitCursor(fake, id, runtimeTabId, "acting", 6);
  await expect.poll(middleOfPicture).toBe(frame);
});

it("masks a screen_run browser card with only a screenshot while a person holds a tab of its thread", async () => {
  const { runtimeTabId } = await mount({ width: 1600, height: 900 }, 120, { screenRunTab: "shot.test" });
  await expect.poll(() => shotCard()?.querySelector("img") ?? null).not.toBeNull();
  reportController(runtimeTabId, "human");
  await expect.poll(() => shotCard()?.textContent ?? "").toContain("A person is in control");
  expect(shotCard()!.querySelector("img")).toBeNull();
  reportController(runtimeTabId, "none");
  await new Promise((resolve) => setTimeout(resolve, 400));
  expect(shotCard()!.querySelector("img")).toBeNull();
});

it("does not give the tab back for another machine's cursor on a tab with the same thread and tab id", async () => {
  const { id, frame, runtimeTabId, fake } = await mount({ width: 1600, height: 900 }, 120);
  await expect.poll(middleOfPicture).toBe(frame);
  reportController(runtimeTabId, "human");
  reportController(runtimeTabId, "none");
  await expect.poll(masked).toBe(true);
  emitCursor(fake, id, `machine-b:${id}:agent-tab`, "acting", 1);
  emitCursor(fake, id, "agent-tab", "acting", 2);
  emitCursor(fake, id, `machine-b:${id}:agent-tab`, "acting", 3);
  await staysMasked(frame);
});

const shotCard = () => document.querySelector<HTMLElement>('aside[aria-label] article[aria-label^="shot.test"]');

it("keeps the hold across a reload, when the desktop no longer reports the person, until the agent acts on that tab", async () => {
  const { id, frame, runtimeTabId, fake } = await mount({ width: 1600, height: 1400 }, 40, { screenRunTab: "shot.test" });
  await expect.poll(middleOfPicture).toBe(frame);
  reportController(runtimeTabId, "human");
  reportController(runtimeTabId, "none");
  await expect.poll(masked).toBe(true);
  // A reloaded window starts from what storage kept; the desktop's "human" expired 750 ms after the last key.
  const { reloadPersonHoldsForTests } = await import("../browser/personHold");
  reloadPersonHoldsForTests();
  await staysMasked(frame);
  expect(shotCard()!.querySelector("img")).toBeNull();
  // The first frame the reloaded window gets for the tab (the host's replay) may predate the hold.
  emitCursor(fake, id, runtimeTabId, "acting", 7);
  await staysMasked(frame);
  emitCursor(fake, id, runtimeTabId, "acting", 8);
  await expect.poll(middleOfPicture).toBe(frame);
  await expect.poll(() => shotCard()?.querySelector("img") ?? null).not.toBeNull();
});

it("ends the hold of a tab closed while this window never showed it", async () => {
  const { id, ref } = await mount({ width: 1600, height: 900 }, 120, { screenRunTab: "shot.test" });
  await expect.poll(() => shotCard()?.querySelector("img") ?? null).not.toBeNull();
  // A tab kept in the thread's right panel and never shown here, held by a person in an earlier window.
  useRightPanelStore.getState().openBrowser(ref, "kept-tab");
  toggleThreadRightPanel(id);
  const kept = goat2RuntimeTabId(ref, "kept-tab");
  localStorage.setItem("goat2:browser-person-hold:v1", JSON.stringify({ [kept]: { threadId: id, at: Date.now() } }));
  const { reloadPersonHoldsForTests } = await import("../browser/personHold");
  reloadPersonHoldsForTests();
  await expect.poll(() => shotCard()?.textContent ?? "").toContain("A person is in control");
  useRightPanelStore.getState().closeSurface(ref, "browser:kept-tab");
  await expect.poll(() => shotCard()?.querySelector("img") ?? null).not.toBeNull();
  expect(localStorage.getItem("goat2:browser-person-hold:v1")).toBeNull();
});

it("does not give the tab back for a frame the cursor store refuses: the same owner moving again after its cursor was hidden", async () => {
  const { id, frame, runtimeTabId, fake } = await mount({ width: 1600, height: 900 }, 120);
  emitCursor(fake, id, runtimeTabId, "acting", 4);
  await expect.poll(middleOfPicture).toBe(frame);
  reportController(runtimeTabId, "human");
  reportController(runtimeTabId, "none");
  await expect.poll(masked).toBe(true);
  // The run's cursor on the tab ends (hidden); a late frame of that same owner is refused by the store, and by the hold.
  emitCursor(fake, id, runtimeTabId, "hidden", 5);
  emitCursor(fake, id, runtimeTabId, "moving", 6);
  await staysMasked(frame);
  // A new run's agent acting on the tab is accepted after the hidden cursor: the tab is the agent's again.
  emitCursor(fake, id, runtimeTabId, "acting", 1, "run-next");
  await expect.poll(middleOfPicture).toBe(frame);
});

it("keeps the hold across a reload when localStorage refuses to store it", async () => {
  const { frame, runtimeTabId } = await mount({ width: 1600, height: 900 }, 120);
  await expect.poll(middleOfPicture).toBe(frame);
  const setItem = localStorage.setItem.bind(localStorage);
  // A full localStorage refuses the hold (other stores keep writing as before).
  const refuse = (key: string, value: string) => {
    if (key === "goat2:browser-person-hold:v1") throw new DOMException("The quota has been exceeded.", "QuotaExceededError");
    setItem(key, value);
  };
  Object.defineProperty(localStorage, "setItem", { configurable: true, value: refuse });
  try {
    reportController(runtimeTabId, "human");
    reportController(runtimeTabId, "none");
    await expect.poll(masked).toBe(true);
  } finally {
    delete (localStorage as unknown as { setItem?: unknown }).setItem;
  }
  const { reloadPersonHoldsForTests } = await import("../browser/personHold");
  reloadPersonHoldsForTests();
  await staysMasked(frame);
});
