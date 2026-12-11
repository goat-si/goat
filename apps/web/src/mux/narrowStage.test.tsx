// @vitest-environment jsdom
// MUX-4: a Space in a window under 880px whose panes no longer fit shows one pane behind the Pane Switcher Strip. The
// strip hides panes without unmounting them and never writes the split tree, so widening restores it bit for bit.
import { act, createElement, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../surfaces.ts", () => ({
  MUX_THREAD_DROP_EVENT: "goat-thread-context-drop",
  muxThreadDropTargetProps: () => ({ "data-thread-context-drop": "true" }),
  useThreadDragPoint: () => null,
}));

import { MuxStage } from "./MuxStage.tsx";
import { activeSpace, paneForEntity, type MuxEntity, type MuxSpace } from "./spaces.ts";
import { createSpacesStore, type SpacesStore } from "./spacesStore.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const chat = (threadKey: string): MuxEntity => ({ kind: "chat", threadKey });
const mounts = new Map<string, number>();

function Probe({ id }: { readonly id: string }) {
  // ratchet-allow react-effect-hooks -- test probe: counts mounts
  useEffect(() => {
    mounts.set(id, (mounts.get(id) ?? 0) + 1);
  }, [id]);
  return createElement("div", { "data-probe": id });
}

let host: HTMLDivElement;
let root: Root;
let store: SpacesStore;
let size = { width: 1200, height: 800 };

function resize(width: number, height = 800) {
  size = { width, height };
  Object.defineProperty(window, "innerWidth", { configurable: true, value: width });
  act(() => window.dispatchEvent(new Event("resize")));
}

function render() {
  act(() => {
    root.render(createElement(MuxStage, {
      single: createElement("div", { "data-single": "" }),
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
      insertIntoComposer: () => true,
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
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const { width, height } = this.hasAttribute("data-mux-stage") ? size : { width: 0, height: 0 };
    return { left: 0, top: 0, right: width, bottom: height, width, height, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  store = createSpacesStore({ storage: null, now: () => 1, setTimer: () => 0, clearTimer: () => {} });
  store.drop({ entity: chat("b"), sourcePaneId: null, zone: "right", singleEntity: chat("a"), maxPanes: 6 });
  store.drop({ entity: chat("c"), sourcePaneId: null, zone: "right", targetPaneId: paneForEntity(space(), chat("b")), singleEntity: chat("a"), maxPanes: 6 });
  resize(1200);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("narrow desktop Pane Switcher Strip", () => {
  it("never shows a [chat | terminal] strip on a single chat, however narrow the window", () => {
    store.dissolveAll();
    render();
    resize(600);
    expect(host.querySelector("[data-mux-pane-strip]")).toBeNull();
    expect(host.querySelector("[data-single]")).not.toBeNull();
  });

  it("shows every pane and no strip at 1200px", () => {
    render();
    expect(host.querySelector("[data-mux-pane-strip]")).toBeNull();
    for (const key of ["a", "b", "c"]) expect(pane(paneForEntity(space(), chat(key)) as string).style.display).toBe("");
  });

  it("at 820px shows only the focused pane behind a 1/N strip, the rest hidden and inert but mounted", () => {
    render();
    resize(820);
    const strip = host.querySelector("[data-mux-pane-strip]");
    expect(strip).not.toBeNull();
    expect(host.querySelector("[data-mux-strip-count]")?.textContent).toMatch(/^\d\/3$/);
    const focused = space().layoutTree.focusedPaneId;
    const hidden = [...host.querySelectorAll<HTMLElement>("[data-mux-pane-id]")].filter((el) => el.dataset.muxPaneId !== focused);
    expect(hidden).toHaveLength(2);
    for (const el of hidden) {
      expect(el.style.display).toBe("none");
      expect(el.hasAttribute("inert")).toBe(true);
    }
    expect(pane(focused).style.display).toBe("");
    expect([...mounts.values()].every((count) => count === 1)).toBe(true);
  });

  it("a strip tab focuses its pane and switching never remounts a pane", () => {
    render();
    resize(820);
    const paneA = paneForEntity(space(), chat("a")) as string;
    act(() => host.querySelector<HTMLButtonElement>("[data-mux-strip-tab=\"" + paneA + "\"]")?.click());
    expect(space().layoutTree.focusedPaneId).toBe(paneA);
    expect(pane(paneA).style.display).toBe("");
    expect(host.querySelector("[data-mux-strip-count]")?.textContent).toBe("1/3");
    act(() => host.querySelector<HTMLButtonElement>("[data-mux-strip-next]")?.click());
    expect(host.querySelector("[data-mux-strip-count]")?.textContent).toBe("2/3");
    expect([...mounts.values()].every((count) => count === 1)).toBe(true);
  });

  it("820px -> 1200px restores the split tree and weights bit for bit", () => {
    render();
    const root0 = JSON.stringify(space().layoutTree.root);
    resize(820);
    act(() => host.querySelector<HTMLButtonElement>("[data-mux-strip-prev]")?.click());
    resize(1200);
    expect(host.querySelector("[data-mux-pane-strip]")).toBeNull();
    expect(JSON.stringify(space().layoutTree.root)).toBe(root0);
    for (const el of host.querySelectorAll<HTMLElement>("[data-mux-pane-id]")) expect(el.style.display).toBe("");
  });

  it("keeps the split at 820px while every pane still fits", () => {
    store = createSpacesStore({ storage: null, now: () => 1, setTimer: () => 0, clearTimer: () => {} });
    store.drop({ entity: chat("b"), sourcePaneId: null, zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    render();
    resize(860);
    expect(host.querySelector("[data-mux-pane-strip]")).toBeNull();
  });
});
