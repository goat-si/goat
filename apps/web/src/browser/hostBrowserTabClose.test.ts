// @vitest-environment jsdom
// Hosted web (no desktop preview bridge): the connected host's own threads show their Browser tabs from the host's live
// view, so a person's close must close the host's real tab (live_view_close_tab). A local thread in the desktop app
// closes its own <webview> instead, and non-browser tabs send nothing.
import { afterEach, describe, expect, it } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";

const { emptyState } = await import("../host/store.ts");
const { thread_card__example } = await import("../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore, selectThreadRightPanelState } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { terminalSurfaceCloses } = await import("../terminal/terminalSurfaceClose.ts");
const { closeHostBrowserTabs, hostServedBrowserThread } = await import("./hostBrowserTabClose.ts");

const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-host"));

function fakeClient() {
  const state = emptyState();
  state.cards["t-host"] = { ...thread_card__example, id: "t-host", archivedAt: null, fenced: null, machine: null } as never;
  const closes: unknown[] = [];
  return {
    closes,
    client: {
      getSnapshot: () => ({ state }) as never,
      liveViewCloseTab: async (input: unknown) => {
        closes.push(input);
        return { ok: true as const, value: {} };
      },
    },
  };
}

function panel(...tabIds: string[]) {
  for (const tabId of tabIds) useRightPanelStore.getState().openBrowser(ref, tabId);
  useRightPanelStore.getState().open(ref, "files");
  return selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces;
}

afterEach(() => useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} }));

describe("closing host-served Browser tabs", () => {
  it("serves a hosted window's own host thread from the host, and a desktop window's local thread itself", () => {
    const { client } = fakeClient();
    expect(hostServedBrowserThread(client as never, ref, false)).toEqual({ threadId: "t-host", machine: null });
    expect(hostServedBrowserThread(client as never, ref, true)).toBeNull();
  });

  it("close all, close others and close to the right each close every closed Browser tab on the host", async () => {
    const { client, closes } = fakeClient();
    const closeOn = () => terminalSurfaceCloses(ref, null, (closed) => closeHostBrowserTabs(client as never, ref, closed, false));
    const surfaces = panel("tab-1", "tab-2", "tab-3", "tab-4");
    const ids = surfaces.map((surface) => surface.id);
    expect(ids).toEqual(["browser:tab-1", "browser:tab-2", "browser:tab-3", "browser:tab-4", "files"]);

    closeOn().closeSurfacesToRight(surfaces[2]!);
    await Promise.resolve();
    expect(closes).toEqual([{ threadId: "t-host", tabId: "tab-4" }]);

    closeOn().closeOtherSurfaces(surfaces[1]!);
    await Promise.resolve();
    expect(closes.slice(1)).toEqual([{ threadId: "t-host", tabId: "tab-1" }, { threadId: "t-host", tabId: "tab-3" }]);

    closeOn().closeAllSurfaces();
    await Promise.resolve();
    expect(closes.slice(3)).toEqual([{ threadId: "t-host", tabId: "tab-2" }]);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces).toEqual([]);
  });

  it("sends nothing for a local thread in the desktop app or for other tab kinds", async () => {
    const { client, closes } = fakeClient();
    const surfaces = panel("tab-1");
    closeHostBrowserTabs(client as never, ref, surfaces, true);
    closeHostBrowserTabs(client as never, ref, surfaces.filter((surface) => surface.kind !== "preview"), false);
    await Promise.resolve();
    expect(closes).toEqual([]);
  });
});
