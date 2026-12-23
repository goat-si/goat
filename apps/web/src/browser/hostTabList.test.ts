// @vitest-environment jsdom
// Hosted web: a Browser tab that closed on its host while this window was offline sends no closed record any more. The
// next complete tab list (tabsComplete) names every open tab, so the panel drops the rest.
import { afterEach, describe, expect, it } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { BrowserOwnerEvent } from "../host/client.ts";

const { emptyState } = await import("../host/store.ts");
const { threadKey } = await import("../host/threadIdentity.ts");
const { thread_card__example } = await import("../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore, selectThreadRightPanelState } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { watchHostTabLists } = await import("./hostTabList.ts");

const THREAD = "t-host";
const refOf = (key: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(key));
const openTabs = (key = THREAD) =>
  selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, refOf(key)).surfaces.map((surface) => surface.id);
const runtimeId = (tabId: string) => JSON.stringify(["goat2-local", THREAD, null, tabId]);

function setup(hasBridge = false, machine: { nodeId: string; name: string } | null = null) {
  const state = emptyState();
  state.cards[threadKey(THREAD, machine)] = { ...thread_card__example, id: THREAD, archivedAt: null, fenced: null, machine } as never;
  const gone: string[] = [];
  const onEvent = watchHostTabLists({ getSnapshot: () => ({ state }) as never }, (_thread, tabId) => gone.push(tabId), hasBridge);
  const owner = (tabId: string, closed = false) =>
    onEvent({ type: "browser_tab_owner", subId: "s", threadId: THREAD, tabId, generation: 1, sequence: 1, owner: "agent", ...(closed ? { closed: true } : {}) } as BrowserOwnerEvent);
  const reset = (threadId: string | null = THREAD) => onEvent({ type: "browser_tab_owners_reset", threadId });
  const end = (extra: object = { tabsComplete: true }) =>
    onEvent({ type: "browser_tab_owners_caught_up", subId: "s", threadId: THREAD, ownerEpoch: "e", ...extra } as BrowserOwnerEvent);
  return { gone, owner, reset, end };
}
const open = (...tabIds: string[]) => {
  for (const tabId of tabIds) useRightPanelStore.getState().openBrowser(refOf(THREAD), tabId);
};

afterEach(() => useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} }));

describe("a host's complete Browser tab list", () => {
  it("a tab closed while offline leaves the panel, named ones and other surfaces stay", () => {
    open("tab-1", "tab-2", "tab-3");
    useRightPanelStore.getState().open(refOf(THREAD), "files");
    const { gone, owner, reset, end } = setup();
    reset();
    // The desktop relay names a tab by its runtime id, the headless browser by its bare one.
    owner(runtimeId("tab-1"));
    owner("tab-3");
    end();
    expect(openTabs()).toEqual(["browser:tab-1", "browser:tab-3", "files"]);
    expect(gone).toEqual(["tab-2"]);
  });

  it("an empty complete list clears every host tab of its thread only", () => {
    open("tab-1");
    useRightPanelStore.getState().openBrowser(refOf("t-other"), "tab-9");
    const { reset, end } = setup();
    reset();
    end();
    expect(openTabs()).toEqual([]);
    expect(openTabs("t-other")).toEqual(["browser:tab-9"]);
  });

  it("a window that starts listening after the list ended (a page reload) drops the tabs too", () => {
    open("tab-1", "tab-2");
    const { owner, reset, end } = setup();
    // HostClient.subscribeBrowserOwners replays to a late listener: one reset for every thread, the owners, the marker.
    reset(null);
    owner("tab-1");
    end();
    expect(openTabs()).toEqual(["browser:tab-1"]);
  });

  it("an older host's short list removes nothing", () => {
    open("tab-1", "tab-2");
    const { gone, owner, reset, end } = setup();
    reset();
    owner("tab-1");
    end({});
    end({ tabsComplete: false });
    expect(openTabs()).toEqual(["browser:tab-1", "browser:tab-2"]);
    expect(gone).toEqual([]);
  });

  it("keeps a tab opened after the list began, and the blank new tab", () => {
    open("tab-1");
    const { owner, reset, end } = setup();
    reset();
    owner("tab-1");
    open("tab-new");
    useRightPanelStore.getState().openBrowser(refOf(THREAD), null);
    end();
    expect(openTabs()).toEqual(["browser:tab-1", "browser:tab-new", "browser:new"]);
  });

  it("starts over on a reset, so a list cut short by lag names nothing", () => {
    open("tab-1", "tab-2");
    const { owner, reset, end } = setup();
    reset();
    owner("tab-1");
    owner("tab-2");
    reset();
    owner("tab-2");
    end();
    expect(openTabs()).toEqual(["browser:tab-2"]);
  });

  it("counts a tab closed after it was listed as gone", () => {
    open("tab-1", "tab-2");
    const { owner, reset, end } = setup();
    reset();
    owner("tab-1");
    owner("tab-2");
    owner("tab-2", true);
    end();
    expect(openTabs()).toEqual(["browser:tab-1"]);
  });

  it("leaves tabs this desktop window draws, and another machine's tabs, alone", () => {
    open("tab-1");
    const desktop = setup(true);
    desktop.reset();
    desktop.end();
    expect(openTabs()).toEqual(["browser:tab-1"]);

    const machine = { nodeId: "node-b", name: "Studio" };
    const key = threadKey(THREAD, machine);
    useRightPanelStore.getState().openBrowser(refOf(key), "tab-r");
    const remote = setup(false, machine);
    remote.reset();
    remote.end();
    expect(openTabs(key)).toEqual(["browser:tab-r"]);
  });
});
