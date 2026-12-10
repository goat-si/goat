// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { paneProtectedFromPrune, UNKNOWN_FLEET } from "./fleetGuard.ts";
import { activeSpace, paneForEntity, reconcileSpaces, spacePanes, type MuxEntity, type MuxSpace } from "./spaces.ts";
import { createSpacesStore, type SpacesStore } from "./spacesStore.ts";
import { useLeaveSpaceOnOutsideOpen } from "./useLeaveSpace.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const chat = (threadKey: string): MuxEntity => ({ kind: "chat", threadKey });

describe("reconcile never judges a remote pane before the fleet lists its machine online", () => {
  it("protects remote panes while the fleet is unknown or the machine is offline or unlisted", () => {
    expect(paneProtectedFromPrune(null, UNKNOWN_FLEET)).toBe(false);
    expect(paneProtectedFromPrune("n2", UNKNOWN_FLEET)).toBe(true);
    expect(paneProtectedFromPrune("n2", { known: true, online: new Set(), offline: new Set(["n2"]) })).toBe(true);
    expect(paneProtectedFromPrune("n2", { known: true, online: new Set(["n3"]), offline: new Set() })).toBe(true);
    expect(paneProtectedFromPrune("n2", { known: true, online: new Set(["n2"]), offline: new Set() })).toBe(false);
  });

  it("keeps a remote pane whose card is missing while the fleet has not answered", () => {
    const store = createSpacesStore({ storage: null, now: () => 1, setTimer: () => 0, clearTimer: () => {} });
    store.drop({ entity: chat("remote-b"), sourcePaneId: null, zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    const state = store.getSnapshot().spaces;
    const facts = (fleet: typeof UNKNOWN_FLEET) => ({
      threadExists: (key: string) => key === "a",
      terminalExists: () => null,
      machineOffline: (e: MuxEntity) => paneProtectedFromPrune(e.threadKey.startsWith("remote") ? "n2" : null, fleet),
    });
    expect(reconcileSpaces(state, facts(UNKNOWN_FLEET))).toBe(state);
    expect(reconcileSpaces(state, facts({ known: true, online: new Set(["n2"]), offline: new Set() })).spaces).toEqual([]);
  });
});

describe("leaving a Space on an outside open", () => {
  let host: HTMLDivElement;
  let root: Root;
  let store: SpacesStore;
  function Probe({ threadId }: { readonly threadId: string | null }) {
    useLeaveSpaceOnOutsideOpen(store, threadId, false);
    return null;
  }
  const render = (threadId: string | null) => act(() => root.render(createElement(Probe, { threadId })));
  const space = () => activeSpace(store.getSnapshot().spaces) as MuxSpace | null;

  beforeEach(() => {
    host = document.createElement("div");
    root = createRoot(host);
    store = createSpacesStore({ storage: null, now: () => 1, setTimer: () => 0, clearTimer: () => {} });
    store.drop({ entity: chat("b"), sourcePaneId: null, zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    store.drop({ entity: chat("c"), sourcePaneId: null, zone: "bottom", maxPanes: 6 });
  });
  afterEach(() => act(() => root.unmount()));

  it("keeps the Space when the focused pane is detached while the open thread still names it", () => {
    render("a");
    const current = space() as MuxSpace;
    act(() => { store.focusPane(current.id, paneForEntity(current, chat("a")) as string); });
    act(() => { store.detach(current.id, paneForEntity(current, chat("a")) as string); });
    render("a");
    expect(space()?.id).toBe(current.id);
    expect(spacePanes(space() as MuxSpace)).toHaveLength(2);
  });

  it("shows the single view when the app opens a thread the Space does not show", () => {
    render("a");
    render("b");
    expect(space()).not.toBeNull();
    render("z");
    expect(space()).toBeNull();
    expect(store.getSnapshot().spaces.spaces).toHaveLength(1);
  });
});

