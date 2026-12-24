// @vitest-environment jsdom
import { act, createElement, useEffect, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../surfaces.ts", () => ({
  MUX_THREAD_DROP_EVENT: "goat-thread-context-drop",
  muxThreadDropTargetProps: () => ({ "data-thread-context-drop": "true" }),
  useThreadDragPoint: () => null,
}));

import { MuxStage } from "./MuxStage.tsx";
import { beginMuxDrag } from "./muxDrag.ts";
import { activeSpace, paneForEntity, spacePanes, type MuxEntity, type MuxSpace } from "./spaces.ts";
import { createSpacesStore, type SpacesStore } from "./spacesStore.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const chat = (threadKey: string): MuxEntity => ({ kind: "chat", threadKey });
const mounts = new Map<string, number>();

function Probe({ id }: { readonly id: string }) {
  // ratchet-allow react-effect-hooks -- test probe: counts mounts
  useEffect(() => {
    mounts.set(id, (mounts.get(id) ?? 0) + 1);
  }, [id]);
  return createElement("div", { "data-probe": id },
    createElement("div", { "data-timeline": id }),
    createElement("div", { "data-chat-composer-area": "", "data-chat-composer-drop-target": "" },
      createElement("div", { "data-thread-context-drop": "true", "data-composer": id }),
      createElement("textarea", { "data-draft": id, defaultValue: "" })));
}

let host: HTMLDivElement;
let root: Root;
let store: SpacesStore;
let inserted: Array<{ threadKey: string; text: string }>;

function render(extra: { single?: ReactNode } = {}) {
  act(() => {
    root.render(createElement(MuxStage, {
      single: extra.single ?? createElement("div", { "data-single": "" }),
      singleEntity: chat("a"),
      narrow: false,
      platform: "MacIntel",
      store,
      renderChat: (key: string) => createElement(Probe, { id: key }),
      renderTerminal: () => null,
      titleOf: (e: MuxEntity) => "Title " + e.threadKey,
      machineOffline: () => false,
      machineName: () => "This machine",
      onFocusThread: () => {},
      onShowSingle: () => {},
      insertIntoComposer: (threadKey: string, text: string) => { inserted.push({ threadKey, text }); return true; },
    }));
  });
}

function space(): MuxSpace {
  return activeSpace(store.getSnapshot().spaces) as MuxSpace;
}

function pane(id: string): HTMLElement {
  return host.querySelector<HTMLElement>("[data-mux-pane-id=\"" + id + "\"]") as HTMLElement;
}

beforeEach(() => {
  mounts.clear();
  inserted = [];
  // End any drag a failed test left in flight.
  document.dispatchEvent(new MouseEvent("pointercancel"));
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  store = createSpacesStore({ storage: null, now: () => 1, setTimer: () => 0, clearTimer: () => {} });
  store.drop({ entity: chat("b"), sourcePaneId: null, zone: "right", singleEntity: chat("a"), maxPanes: 6 });
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("zoomed pane", () => {
  it("hides siblings with display: none + inert and never unmounts them", () => {
    render();
    const paneA = paneForEntity(space(), chat("a")) as string;
    const paneB = paneForEntity(space(), chat("b")) as string;
    const draftB = host.querySelector<HTMLTextAreaElement>("[data-draft=\"b\"]") as HTMLTextAreaElement;
    draftB.value = "typed in b";
    expect(mounts).toEqual(new Map([["a", 1], ["b", 1]]));

    act(() => store.toggleZoom(space().id, paneA));
    expect(pane(paneB).style.display).toBe("none");
    expect(pane(paneB).hasAttribute("inert")).toBe(true);
    expect(pane(paneA).style.display).toBe("");
    const pill = host.querySelector<HTMLButtonElement>("button[data-mux-zoom-pill]") as HTMLButtonElement;
    expect(pill.textContent).toBe("1/2");
    expect(pill.getAttribute("aria-label")).toBe("Zoomed (1/2) \u00b7 \u2318\u21e7\u21a9");
    expect(host.querySelector("[data-mux-divider]")?.getAttribute("style")).toContain("display: none");

    act(() => pill.click());
    expect(pane(paneB).style.display).toBe("");
    expect(pane(paneB).hasAttribute("inert")).toBe(false);
    expect(host.querySelector("[data-draft=\"b\"]")).toBe(draftB);
    expect(draftB.value).toBe("typed in b");
    expect(mounts).toEqual(new Map([["a", 1], ["b", 1]]));
  });

  it("focusing a sibling (pointer down in it) leaves the zoom", () => {
    render();
    const paneA = paneForEntity(space(), chat("a")) as string;
    const paneB = paneForEntity(space(), chat("b")) as string;
    act(() => store.toggleZoom(space().id, paneB));
    act(() => store.focusPane(space().id, paneA));
    expect(space().layoutTree.maximizedPaneId).toBeNull();
    expect(pane(paneB).style.display).toBe("");
  });
});

describe("pane chrome", () => {
  const press = (node: Element, key: string, init: KeyboardEventInit = {}) => act(() => { node.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init })); });
  const action = (id: string, name: string) => pane(id).querySelector<HTMLButtonElement>("[data-mux-pane-action=\"" + name + "\"]") as HTMLButtonElement;
  const weights = () => (space().layoutTree.root as { weights: readonly number[] }).weights;

  it("marks one active pane with the dot and quiets the actions of the others", () => {
    render();
    const paneA = paneForEntity(space(), chat("a")) as string;
    const paneB = paneForEntity(space(), chat("b")) as string;
    act(() => store.focusPane(space().id, paneA));
    const marks = (id: string) => [pane(id).dataset.focused, pane(id).querySelector(".goat2-pane-dot")?.getAttribute("data-on"), pane(id).querySelector(".goat2-pane-actions")?.getAttribute("data-quiet")];
    expect(marks(paneA)).toEqual(["true", "true", null]);
    expect(marks(paneB)).toEqual(["false", "false", "true"]);
    act(() => { pane(paneB).dispatchEvent(new MouseEvent("pointerdown", { bubbles: true })); });
    expect(marks(paneB)).toEqual(["true", "true", null]);
    // Tabbing from one pane into the next moves the mark too.
    act(() => (host.querySelector("[data-draft=\"b\"]") as HTMLElement).focus());
    act(() => (host.querySelector("[data-draft=\"a\"]") as HTMLElement).focus());
    expect(marks(paneA)).toEqual(["true", "true", null]);
  });

  it("offers split, zoom, menu and close, and zooms from its button", () => {
    render();
    const paneA = paneForEntity(space(), chat("a")) as string;
    expect([...pane(paneA).querySelectorAll(".goat2-pane-actions > .goat2-pane-btn")]).toHaveLength(5);
    // No split callback is wired here: the control keeps its place and says it cannot run.
    expect(action(paneA, "split-right").getAttribute("aria-disabled")).toBe("true");
    act(() => action(paneA, "zoom").click());
    expect(space().layoutTree.maximizedPaneId).toBe(paneA);
  });

  it("resizes a split from the keyboard and evens it with Enter", () => {
    render();
    const divider = host.querySelector("[data-mux-divider]") as HTMLElement;
    press(divider, "ArrowRight", { shiftKey: true });
    expect(weights()).toEqual([60, 40]);
    expect(divider.getAttribute("aria-valuetext")).toBe("60%");
    press(divider, "Enter");
    expect(weights()).toEqual([50, 50]);
  });

  it("the second click of a double-click never closes the next pane", () => {
    store.drop({ entity: chat("c"), sourcePaneId: null, zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    render();
    const before = spacePanes(space()).length;
    const close = pane(paneForEntity(space(), chat("a")) as string).querySelector("[data-mux-pane-close]") as HTMLElement;
    expect(close.querySelector("svg")).not.toBeNull();
    act(() => { close.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 })); });
    expect(spacePanes(space())).toHaveLength(before);
    act(() => { close.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })); });
    expect(spacePanes(space()).length).toBeLessThan(before);
  });

  it("swaps two panes and keeps the first one focused, twice in a row", () => {
    const paneA = paneForEntity(space(), chat("a")) as string;
    const paneB = paneForEntity(space(), chat("b")) as string;
    const order = () => spacePanes(space()).map((p) => p.id);
    const before = order();
    store.swapPanes(space().id, paneA, paneB);
    expect(order()).toEqual([...before].reverse());
    expect(space().layoutTree.focusedPaneId).toBe(paneA);
    store.swapPanes(space().id, paneA, paneB);
    expect(order()).toEqual(before);
  });
});

describe("Composer-First Drop Precedence on the stage", () => {
  let hit: Element | null;
  beforeEach(() => {
    hit = null;
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => hit });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const id = (this as HTMLElement).dataset?.muxPaneId;
      const paneA = paneForEntity(space(), chat("a"));
      const left = id === undefined ? 0 : id === paneA ? 0 : 641;
      const width = id === undefined ? 1281 : 640;
      return { left, top: 0, width, height: 600, right: left + width, bottom: 600, x: left, y: 0, toJSON: () => ({}) } as DOMRect;
    });
  });

  const move = (x: number, y: number, over: Element | null) => {
    hit = over;
    act(() => { document.dispatchEvent(new MouseEvent("pointermove", { clientX: x, clientY: y })); });
  };
  const stage = () => host.querySelector<HTMLElement>("[data-mux-stage]") as HTMLElement;

  it("shows the split preview outside composers, switches to the composer ring inside one, never both", () => {
    render();
    const paneB = paneForEntity(space(), chat("b")) as string;
    const paneA = paneForEntity(space(), chat("a")) as string;
    beginMuxDrag({ clientX: 0, clientY: 0, button: 0, isPrimary: true, pointerType: "mouse" }, { entity: chat("c"), sourcePaneId: null, label: "C" });
    move(1270, 300, host.querySelector("[data-timeline=\"b\"]"));
    expect(stage().dataset.pendingSplit).toBe(paneB + ":right");
    expect(stage().dataset.dragOverComposer).toBeUndefined();
    expect(host.querySelector("[data-mux-drop-preview]")).not.toBeNull();

    move(320, 560, host.querySelector("[data-composer=\"a\"]"));
    expect(stage().dataset.dragOverComposer).toBe(paneA);
    expect(stage().dataset.pendingSplit).toBeUndefined();
    expect(host.querySelector("[data-mux-drop-preview]")).toBeNull();
    expect(host.querySelector("[data-mux-composer-ring]")).not.toBeNull();
  });

  it("a drop on a composer inserts the thread there and leaves the Space untouched", () => {
    render();
    const before = store.getSnapshot().spaces;
    const received: unknown[] = [];
    host.querySelector("[data-composer=\"a\"]")?.addEventListener("goat-thread-context-drop", (e) => received.push((e as CustomEvent).detail));
    beginMuxDrag({ clientX: 0, clientY: 0, button: 0, isPrimary: true, pointerType: "mouse" }, { entity: chat("c"), sourcePaneId: null, label: "C" });
    move(1270, 300, host.querySelector("[data-timeline=\"b\"]"));
    move(320, 560, host.querySelector("[data-composer=\"a\"]"));
    act(() => { document.dispatchEvent(new MouseEvent("pointerup", { clientX: 320, clientY: 560 })); });
    expect(store.getSnapshot().spaces).toBe(before);
    expect(received).toEqual([[{ threadId: "c", environmentId: "goat2-local", title: "C" }]]);
  });

  it("a terminal dropped on a composer is inserted as a mention, never split", () => {
    render();
    const before = store.getSnapshot().spaces;
    const terminal: MuxEntity = { kind: "terminal", threadKey: "a", terminalId: "t9", machineId: "local", cwd: "/repo" };
    beginMuxDrag({ clientX: 0, clientY: 0, button: 0, isPrimary: true, pointerType: "mouse" }, { entity: terminal, sourcePaneId: null, label: "zsh" });
    move(1000, 560, host.querySelector("[data-composer=\"b\"]"));
    act(() => { document.dispatchEvent(new MouseEvent("pointerup", { clientX: 1000, clientY: 560 })); });
    expect(store.getSnapshot().spaces).toBe(before);
    expect(inserted).toEqual([{ threadKey: "b", text: "Terminal zsh (/repo)" }]);
  });

  it("a drop on an edge outside every composer splits the pane", () => {
    render();
    beginMuxDrag({ clientX: 0, clientY: 0, button: 0, isPrimary: true, pointerType: "mouse" }, { entity: chat("c"), sourcePaneId: null, label: "C" });
    move(1270, 300, host.querySelector("[data-timeline=\"b\"]"));
    act(() => { document.dispatchEvent(new MouseEvent("pointerup", { clientX: 1270, clientY: 300 })); });
    expect(spacePanes(space())).toHaveLength(3);
    expect(paneForEntity(space(), chat("c"))).not.toBeNull();
    expect(stage().dataset.pendingSplit).toBeUndefined();
  });
});

