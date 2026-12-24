// @vitest-environment jsdom
// Pinned sidebar rows drag out like every other row (v1 Sidebar.tsx:1461-1492, 1607-1614): past the list's left or
// right edge the drag becomes a thread context drag, so it splits a Mux pane or attaches the thread to a composer, and
// a release out there never reorders the pins. Inside the list the same press still reorders them.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { knowLocalNode } from "../test/localFleet.ts";
import { V1I18n } from "../i18n.tsx";
import { ThreadContextDragGhost } from "../components/chat/ThreadContextDragGhost.tsx";
import { endThreadContextDrag } from "../components/chat/threadContextDrag.ts";
import { V1ThreadComposer, type DroppedThreadContextRef } from "../composer/V1ThreadComposer.tsx";
import { MuxStage } from "../mux/MuxStage.tsx";
import { activeSpace, paneForEntity, spacePanes, type MuxEntity, type MuxSpace } from "../mux/spaces.ts";
import { createSpacesStore, type SpacesStore } from "../mux/spacesStore.ts";
import { ThreadSidebarList, type ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import { DeferredSidebarFlatView, DeferredSidebarStatusView } from "./deferredGroupedViews.ts";
import { SIDEBAR_VIRTUALIZE_THRESHOLD } from "./ThreadSidebarVirtualList.tsx";
import { setSidebarExtraGroupMode } from "./sidebarOrganizeState.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeAll(async () => {
  await Promise.all([
    DeferredSidebarStatusView.preload(),
    DeferredSidebarFlatView.preload(),
  ]);
});

// The person may operate threads on peer-b, so its pin sorts like a local one and takes the pinned drag (without that
// grant a remote pin only drags out, through the plain row handle).
vi.mock("../palette/addProjectTarget.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../palette/addProjectTarget.ts")>()),
  addProjectMachineFor: (environmentId: string | null) => (environmentId === "peer-b" ? { nodeId: "peer-b", name: "Mac Studio" } : null),
}));

const SIDEBAR = { left: 0, right: 280 };
const PANE_A = { left: 300, right: 1100 };
const PANE_B = { left: 1100, right: 1900 };
const ROW_HEIGHT = 40;

function card(id: string, title: string, overrides: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard {
  return {
    id, kind: "user", botId: null, title, projectId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/repo" },
    status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: "2026-12-03T10:00:00.000Z",
    ...overrides,
  } as Goat2SidebarCard;
}

const pinned = (at: string, orderKey: string) => ({ pinnedAt: at, pinOrderKey: orderKey });
const CARDS: Record<string, Goat2SidebarCard> = {
  "pin-one": card("pin-one", "Pinned one", pinned("2026-12-01T00:00:00.000Z", "a0")),
  "pin-two": card("pin-two", "Pinned two", pinned("2026-12-01T00:00:01.000Z", "a1")),
  "peer-b:pin-remote": card("pin-remote", "Pinned remote", { ...pinned("2026-12-01T00:00:02.000Z", "a2"), machine: { nodeId: "peer-b", name: "Mac Studio" } }),
  "plain": card("plain", "Plain thread"),
};

const chat = (threadKey: string): MuxEntity => ({ kind: "chat", threadKey });

let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let hostClient: HostClient;
let store: SpacesStore;
let hit: Element | null;
let reorders: Array<{ threadId: string; orderKey: string }>;
let composerDrops: DroppedThreadContextRef[][];

function rect(left: number, top: number, width: number, height: number): DOMRect {
  return { left, top, width, height, right: left + width, bottom: top + height, x: left, y: top, toJSON: () => ({}) } as DOMRect;
}

/** Layout for jsdom: the sidebar list on the left with one 40px band per row, the stage's two panes on the right. */
function installLayout() {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const el = this as HTMLElement;
    if (el.matches("[data-goat2-thread-list]")) return rect(SIDEBAR.left, 0, SIDEBAR.right - SIDEBAR.left, 800);
    const paneId = el.dataset.muxPaneId;
    if (paneId !== undefined) {
      const side = paneId === paneForEntity(space(), chat("a")) ? PANE_A : PANE_B;
      return rect(side.left, 0, side.right - side.left, 600);
    }
    if (el.matches("[data-mux-stage]")) return rect(PANE_A.left, 0, PANE_B.right - PANE_A.left, 600);
    const row = el.matches("[data-sidebar-row]") ? el : el.querySelector<HTMLElement>("[data-sidebar-row]");
    if (row !== null && el.closest("[data-goat2-thread-list]") !== null) {
      const rows = [...host.querySelectorAll<HTMLElement>("[data-sidebar-row]")];
      return rect(SIDEBAR.left, rows.indexOf(row) * ROW_HEIGHT, SIDEBAR.right - SIDEBAR.left, ROW_HEIGHT - 4);
    }
    return rect(PANE_A.left, 0, PANE_B.right - PANE_A.left, 600);
  });
  Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => hit });
}

function space(): MuxSpace {
  return activeSpace(store.getSnapshot().spaces) as MuxSpace;
}

function ChatProbe({ id }: { readonly id: string }) {
  return createElement("div", { "data-probe": id },
    createElement("div", { "data-timeline": id }),
    createElement("div", { "data-chat-composer-area": "", "data-chat-composer-drop-target": "" },
      createElement(V1ThreadComposer, {
        variant: "thread",
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        dropTargetKey: "thread:" + id,
        onDropThreadContext: (refs: ReadonlyArray<DroppedThreadContextRef>) => composerDrops.push([...refs]),
        picker: createElement("span", null, "Model"),
        send: createElement("button", { type: "button" }, "Send"),
        input: createElement("textarea", { "data-draft": id, defaultValue: "" }),
      })));
}

function mount(extra: { readonly props?: Partial<ThreadSidebarListProps>; readonly cards?: Record<string, Goat2SidebarCard>; readonly withoutSidebar?: boolean } = {}) {
  const noop = () => {};
  const props: ThreadSidebarListProps = {
    cards: { ...CARDS, ...extra.cards }, activeThreadId: null, foldOpen: true, onFoldOpenChange: noop, snoozedOpen: false,
    onSnoozedOpenChange: noop, onOpenThread: noop, onPin: noop, onUnpin: noop,
    onReorderPinned: async (threadId, orderKey) => { reorders.push({ threadId, orderKey }); return true; },
    onRename: noop, onSettle: noop, onUnsettle: noop, onSnooze: noop, onUnsnooze: noop, onSetAutoSettle: noop,
    onArchive: noop, onRegenerateTitle: noop, onDelete: noop, onError: noop, onMarkThreadsRead: async () => new Set<string>(), providers: null,
    ...extra.props,
  };
  const stage = createElement(MuxStage, {
    single: createElement("div", { "data-single": "" }),
    singleEntity: chat("a"),
    narrow: false,
    platform: "MacIntel",
    store,
    renderChat: (key: string) => createElement(ChatProbe, { id: key }),
    renderTerminal: () => null,
    titleOf: (e: MuxEntity) => "Title " + e.threadKey,
    machineOffline: () => false,
    machineName: () => "This machine",
    onFocusThread: () => {},
    onShowSingle: () => {},
    insertIntoComposer: () => true,
  });
  act(() => {
    root.render(createElement(V1I18n, null,
      createElement(HostProvider as import("react").ComponentType<{ value: unknown; children?: ReactNode }>,
        { value: { client: hostClient, now: () => new Date(), desktop: false, build: null } },
        createElement("div", { "data-test-sidebar": "" }, extra.withoutSidebar === true ? null : createElement(ThreadSidebarList, props)),
        stage,
        createElement(ThreadContextDragGhost))));
  });
}

function rowOf(title: string): HTMLElement {
  const row = [...host.querySelectorAll<HTMLElement>("[data-sidebar-row]")].find((el) => el.textContent?.includes(title));
  if (!row) throw new Error("no sidebar row titled " + title);
  return row;
}

let pointerId = 10;
/** Presses a row at its own band, moves through each point (hit = the element under it) and releases at the last. */
function drag(row: HTMLElement, path: ReadonlyArray<{ x: number; y: number; over: Element | null }>, opts: { release?: boolean } = {}) {
  pointerId += 1;
  const start = row.getBoundingClientRect();
  const sx = start.left + 20;
  const sy = start.top + 10;
  hit = row;
  act(() => {
    row.dispatchEvent(new PointerEvent("pointerdown", { pointerId, isPrimary: true, button: 0, buttons: 1, clientX: sx, clientY: sy, bubbles: true, cancelable: true }));
  });
  for (const point of path) {
    hit = point.over;
    act(() => {
      document.dispatchEvent(new PointerEvent("pointermove", { pointerId, buttons: 1, clientX: point.x, clientY: point.y, bubbles: true, cancelable: true }));
    });
  }
  if (opts.release === false) return;
  const last = path[path.length - 1] as { x: number; y: number };
  act(() => {
    document.dispatchEvent(new PointerEvent("pointerup", { pointerId, buttons: 0, clientX: last.x, clientY: last.y, bubbles: true }));
  });
}

const stageEl = () => host.querySelector<HTMLElement>("[data-mux-stage]") as HTMLElement;
const timelineB = () => host.querySelector("[data-timeline=\"b\"]");
const composerA = () => host.querySelector<HTMLElement>("[data-probe=\"a\"] [data-thread-context-drop]") as HTMLElement;
const ghost = () => document.querySelector<HTMLElement>("[data-thread-context-drag-ghost=\"true\"]");

beforeEach(() => {
  window.localStorage.clear();
  Object.defineProperty(window, "matchMedia", {
    configurable: true, writable: true,
    value: () => ({ matches: false, media: "", onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false }),
  });
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  Element.prototype.getAnimations = () => [];
  Element.prototype.scrollIntoView = () => {};
  reorders = [];
  composerDrops = [];
  hit = null;
  hostClient = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  knowLocalNode(hostClient, "origin-mac");
  (hostClient as unknown as { remoteMoreThreadCommands: () => boolean }).remoteMoreThreadCommands = () => true;
  store = createSpacesStore({ storage: null, now: () => 1, setTimer: () => 0, clearTimer: () => {} });
  store.drop({ entity: chat("b"), sourcePaneId: null, zone: "right", singleEntity: chat("a"), maxPanes: 6 });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  installLayout();
  mount();
});

afterEach(() => {
  endThreadContextDrag();
  act(() => root.unmount());
  setSidebarExtraGroupMode(null);
  hostClient.close();
  host.remove();
  vi.restoreAllMocks();
});

describe("pinned sidebar rows drag out of the list as thread context", () => {
  it("splits a Mux pane with a pinned thread dropped on a pane edge, and never reorders the pins", () => {
    const row = rowOf("Pinned one");
    drag(row, [{ x: 120, y: 30, over: row }, { x: 1890, y: 300, over: timelineB() }], { release: false });
    // Past the list's edge the row hands over to the context drag: the ghost follows the pointer and the stage shows
    // its split preview on pane b's right edge.
    expect(ghost()?.textContent).toContain("Pinned one");
    expect(stageEl().dataset.pendingSplit).toBe(paneForEntity(space(), chat("b")) + ":right");
    act(() => {
      document.dispatchEvent(new PointerEvent("pointerup", { pointerId, buttons: 0, clientX: 1890, clientY: 300, bubbles: true }));
    });
    expect(spacePanes(space())).toHaveLength(3);
    expect(paneForEntity(space(), chat("pin-one"))).not.toBeNull();
    expect(ghost()).toBeNull();
    expect(reorders).toEqual([]);
  });

  it("attaches a pinned thread to the composer it is dropped on, with the composer highlighted while over it", () => {
    const row = rowOf("Pinned two");
    drag(row, [{ x: 120, y: 60, over: row }, { x: 500, y: 560, over: composerA() }], { release: false });
    expect(composerA().getAttribute("data-thread-context-over")).toBe("true");
    expect(stageEl().dataset.dragOverComposer).toBe(paneForEntity(space(), chat("a")));
    act(() => {
      document.dispatchEvent(new PointerEvent("pointerup", { pointerId, buttons: 0, clientX: 500, clientY: 560, bubbles: true }));
    });
    expect(composerDrops).toEqual([[expect.objectContaining({ threadId: "pin-two", environmentId: "goat2-local", title: "Pinned two" })]]);
    expect(composerA().getAttribute("data-thread-context-over")).toBeNull();
    expect(spacePanes(space())).toHaveLength(2);
    expect(reorders).toEqual([]);
  });

  it("attaches the thread once to the ringed composer when it is released beside the composer's card", () => {
    const row = rowOf("Pinned two");
    // The second pane's composer: the drop follows the ring, not the first composer on the stage.
    const cardB = host.querySelector<HTMLElement>("[data-probe=\"b\"] [data-thread-context-drop]") as HTMLElement;
    const takenByB: unknown[] = [];
    cardB.addEventListener("goat-thread-context-drop", (event) => takenByB.push((event as CustomEvent).detail));
    drag(row, [{ x: 120, y: 60, over: row }, { x: 1110, y: 560, over: cardB.closest("[data-chat-composer-drop-target]") }], { release: false });
    expect(stageEl().dataset.dragOverComposer).toBe(paneForEntity(space(), chat("b")));
    expect(host.querySelector("[data-mux-composer-ring]")).not.toBeNull();
    act(() => {
      document.dispatchEvent(new PointerEvent("pointerup", { pointerId, buttons: 0, clientX: 1110, clientY: 560, bubbles: true }));
    });
    expect(composerDrops).toEqual([[expect.objectContaining({ threadId: "pin-two", environmentId: "goat2-local", title: "Pinned two" })]]);
    expect(takenByB).toHaveLength(1);
    expect(host.querySelector("[data-mux-composer-ring]")).toBeNull();
    expect(spacePanes(space())).toHaveLength(2);
    expect(reorders).toEqual([]);
  });

  it("keeps a remote pinned thread's machine on both a split and a composer drop", () => {
    const row = rowOf("Pinned remote");
    drag(row, [{ x: 120, y: 100, over: row }, { x: 1890, y: 300, over: timelineB() }]);
    const remoteKeys = spacePanes(space()).flatMap((p) => (p.content.kind === "chat" && p.content.threadKey !== null ? [p.content.threadKey] : []));
    expect(remoteKeys).toHaveLength(3);
    expect(remoteKeys.some((key) => key !== "pin-remote" && key.includes("pin-remote") && key.includes("peer-b"))).toBe(true);

    drag(rowOf("Pinned remote"), [{ x: 120, y: 100, over: row }, { x: 500, y: 560, over: composerA() }]);
    expect(composerDrops).toEqual([[expect.objectContaining({ threadId: "pin-remote", environmentId: "peer-b", title: "Pinned remote" })]]);
    expect(reorders).toEqual([]);
  });

  it("still reorders the pins when the drag stays inside the list", () => {
    const shown = () => [...host.querySelectorAll<HTMLElement>("[data-sidebar-row]")].map((el) => el.getAttribute("data-sidebar-row"));
    const [first, second] = shown();
    const row = host.querySelector<HTMLElement>("[data-sidebar-row=\"" + first + "\"]") as HTMLElement;
    const target = (host.querySelector("[data-sidebar-row=\"" + second + "\"]") as HTMLElement).getBoundingClientRect();
    // One row height down: the dragged row's centre lands on the second row's.
    drag(row, [{ x: 120, y: 20 }, { x: 120, y: target.top + 8 }, { x: 120, y: target.top + 10 }].map((p) => ({ ...p, over: row })));
    expect(ghost()).toBeNull();
    expect(reorders.length).toBeGreaterThan(0);
    expect(shown().slice(0, 2)).toEqual([second, first]);
  });

  it("never reorders when a pin sorted inside the list is released outside it", () => {
    const shown = () => [...host.querySelectorAll<HTMLElement>("[data-sidebar-row]")].map((el) => el.getAttribute("data-sidebar-row"));
    const before = shown();
    const row = host.querySelector<HTMLElement>("[data-sidebar-row=\"" + before[0] + "\"]") as HTMLElement;
    const target = (host.querySelector("[data-sidebar-row=\"" + before[1] + "\"]") as HTMLElement).getBoundingClientRect();
    drag(row, [
      { x: 120, y: 20, over: row },
      { x: 120, y: target.top + 10, over: row },
      // Past the right edge, over nothing that takes a drop.
      { x: 290, y: target.top + 10, over: null },
    ]);
    expect(reorders).toEqual([]);
    expect(shown()).toEqual(before);
    expect(ghost()).toBeNull();
    expect(spacePanes(space())).toHaveLength(2);
  });

  it("cancels a pinned drag whose list goes away mid-drag: the ghost clears and a later release drops nothing", () => {
    const row = rowOf("Pinned one");
    drag(row, [{ x: 120, y: 30, over: row }, { x: 500, y: 560, over: composerA() }], { release: false });
    expect(ghost()).not.toBeNull();
    mount({ withoutSidebar: true });
    expect(host.querySelector("[data-sidebar-row]")).toBeNull();
    expect(ghost()).toBeNull();
    expect(composerA().getAttribute("data-thread-context-over")).toBeNull();
    hit = composerA();
    act(() => {
      document.dispatchEvent(new PointerEvent("pointermove", { pointerId, buttons: 1, clientX: 510, clientY: 560, bubbles: true, cancelable: true }));
      document.dispatchEvent(new PointerEvent("pointerup", { pointerId, buttons: 0, clientX: 510, clientY: 560, bubbles: true }));
    });
    expect(ghost()).toBeNull();
    expect(composerDrops).toEqual([]);
    expect(spacePanes(space())).toHaveLength(2);
  });

  const settledFiller = () => Object.fromEntries(Array.from({ length: SIDEBAR_VIRTUALIZE_THRESHOLD }, (_, i) => {
    const id = "settled-" + String(i).padStart(4, "0");
    return [id, card(id, "Settled " + i, { updatedAt: "2026-11-01T00:00:00.000Z" })];
  }));
  it.each([
    { view: "projects", setup: () => mount({ props: { sidebarView: "projects" } }) },
    { view: "status", setup: () => { setSidebarExtraGroupMode("status"); mount(); } },
    { view: "none", setup: () => { setSidebarExtraGroupMode("none"); mount(); } },
    { view: "virtualized activity", setup: () => mount({ cards: settledFiller() }) },
  ])("drags a pinned row out of the $view sidebar view onto a composer", ({ view, setup }) => {
    act(() => root.unmount());
    root = createRoot(host);
    setup();
    if (view === "virtualized activity") {
      expect(host.querySelector("[data-goat2-thread-list-virtualized]")).not.toBeNull();
    } else {
      expect(host.querySelector("[data-sidebar-view=\"" + view + "\"]")).not.toBeNull();
    }
    const row = rowOf("Pinned one");
    drag(row, [{ x: 120, y: 30, over: row }, { x: 500, y: 560, over: composerA() }], { release: false });
    expect(ghost()?.textContent).toContain("Pinned one");
    expect(composerA().getAttribute("data-thread-context-over")).toBe("true");
    act(() => {
      document.dispatchEvent(new PointerEvent("pointerup", { pointerId, buttons: 0, clientX: 500, clientY: 560, bubbles: true }));
    });
    expect(composerDrops).toEqual([[expect.objectContaining({ threadId: "pin-one", environmentId: "goat2-local" })]]);
    expect(reorders).toEqual([]);
  });
});


describe("sidebar display parents", () => {
  const menuFor = async (title: string) => {
    const row = rowOf(title);
    act(() => {
      row.dispatchEvent(new PointerEvent("pointerdown", { button: 2, bubbles: true }));
      row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    });
    // The fallback menu starts accepting pointer clicks on its first layout frame.
    await act(async () => { await new Promise(requestAnimationFrame); });
    const move = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent === "Move");
    if (move) {
      act(() => { move.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false })); });
      await act(async () => { await new Promise(requestAnimationFrame); });
    }
    return [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
  };
  const release = () => act(() => {
    document.dispatchEvent(new PointerEvent("pointerup", { pointerId, clientX: 120, clientY: 20, bubbles: true }));
  });
  it("marks the parent during a plain drag, sends one edge and leaves pins in place", () => {
    const command = vi.spyOn(hostClient, "command").mockResolvedValue({ type: "command_result", reqId: "move", ok: true });
    const parent = rowOf("Pinned one");
    drag(rowOf("Plain thread"), [{ x: 120, y: 20, over: parent }], { release: false });
    expect(parent.dataset.threadParentOver).toBe("true");
    release();
    expect(parent.dataset.threadParentOver).toBeUndefined();
    expect(command.mock.calls).toEqual([[{ type: "set_thread_parent", threadId: "plain", parentThreadId: "pin-one" }]]);
    expect(reorders).toEqual([]);
  });

  it("does not accept cross-machine drops or a cycle introduced after hover", () => {
    const command = vi.spyOn(hostClient, "command");
    const foreign = rowOf("Pinned remote");
    drag(rowOf("Plain thread"), [{ x: 120, y: 100, over: foreign }]);
    expect(foreign.dataset.threadParentOver).toBeUndefined();
    const parent = rowOf("Pinned one");
    drag(rowOf("Plain thread"), [{ x: 120, y: 20, over: parent }], { release: false });
    expect(parent.dataset.threadParentOver).toBe("true");
    mount({ cards: { "pin-one": { ...CARDS["pin-one"]!, organizedParentThreadId: "plain" } } });
    release();
    expect(parent.dataset.threadParentOver).toBeUndefined();
    expect(command).not.toHaveBeenCalled();
  });

  it.each(["peer-denied", "peer-b"])("checks operate access and scopes a remote move on %s", (nodeId) => {
    const command = vi.spyOn(hostClient, "command").mockResolvedValue({ type: "command_result", reqId: "move", ok: true });
    const machine = { nodeId, name: nodeId };
    mount({ cards: { peer: card("peer", "Peer row", { machine }), other: card("other", "Other row", { machine }) } });
    drag(rowOf("Peer row"), [{ x: 120, y: 80, over: rowOf("Other row") }]);
    if (nodeId === "peer-denied") expect(command).not.toHaveBeenCalled();
    else expect(command.mock.calls).toEqual([[{ type: "set_thread_parent", threadId: "peer", parentThreadId: "other", machine }]]);
  });

  it("searches only eligible same-machine rows and accepts the keyboard pick", async () => {
    const command = vi.spyOn(hostClient, "command").mockResolvedValue({ type: "command_result", reqId: "move", ok: true });
    const items = await menuFor("Plain thread");
    expect(items.some((item) => item.textContent === "Move to top level")).toBe(false);
    await act(async () => {
      items.find((item) => item.textContent === "Move under thread…")!.click();
      await import("./ThreadParentPicker.tsx");
    });
    const picker = document.querySelector<HTMLElement>("[data-thread-parent-picker]")!;
    const input = picker.querySelector<HTMLInputElement>("input")!;
    expect(picker.textContent).not.toContain("Pinned remote");
    expect(picker.textContent).toContain("Pinned one");
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "TWO");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(picker.textContent).not.toContain("Pinned one");
    expect(picker.textContent).toContain("Pinned two");
    act(() => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    expect(command.mock.calls).toEqual([[{ type: "set_thread_parent", threadId: "plain", parentThreadId: "pin-two" }]]);
    expect(picker.isConnected).toBe(false);
  });

  it("moves a launched row to the top in one pick and reports a refusal", async () => {
    const onError = vi.fn();
    const command = vi.spyOn(hostClient, "command").mockResolvedValue({
      type: "command_result", reqId: "move", ok: false,
      error: { code: "permission_denied", reason: "not_allowed", message: "Move denied", retryable: false },
    });
    mount({ cards: { plain: { ...CARDS.plain!, launchedBy: { kind: "launch", threadId: "missing" } } }, props: { onError } });
    const items = await menuFor("Plain thread");
    expect(items.some((item) => item.textContent === "Move under thread…")).toBe(true);
    await act(async () => items.find((item) => item.textContent === "Move to top level")!.click());
    expect(command.mock.calls).toEqual([[{ type: "set_thread_parent", threadId: "plain", parentThreadId: null }]]);
    expect(onError).toHaveBeenCalledWith("Move denied");
  });
});
