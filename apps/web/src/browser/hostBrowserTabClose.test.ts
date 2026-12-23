// @vitest-environment jsdom
// Hosted web (no desktop preview bridge): the connected host's own threads show their Browser tabs from the host's live
// view, so a person's close must close the host's real tab (live_view_close_tab). A local thread in the desktop app
// closes its own <webview> instead, and non-browser tabs send nothing.
import { afterEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";

const { emptyState } = await import("../host/store.ts");
const { thread_card__example } = await import("../../../../packages/contracts-rs/test/fixtures.gen.ts");
const { useRightPanelStore, selectThreadRightPanelState } = await import("../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");
const { terminalSurfaceCloses } = await import("../terminal/terminalSurfaceClose.ts");
const { closeHostBrowserTabs, closeHostServedSurfaceOfClosedTab, dropUnlistedHostTabs, hostServedBrowserThread } = await import("./hostBrowserTabClose.ts");
const { toastManager } = await import("../components/ui/toast");

const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-host"));

type Answer = { ok: true; value: object } | { ok: false; error: { code: string; reason: string; message: string } };

function fakeClient(answer: () => Promise<Answer> = async () => ({ ok: true, value: {} })) {
  const state = emptyState();
  state.cards["t-host"] = { ...thread_card__example, id: "t-host", archivedAt: null, fenced: null, machine: null } as never;
  const closes: unknown[] = [];
  return {
    closes,
    client: {
      getSnapshot: () => ({ state }) as never,
      liveViewCloseTab: async (input: unknown) => {
        closes.push(input);
        return answer();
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
    await vi.waitFor(() => expect(closes).toHaveLength(1));
    expect(closes).toEqual([{ threadId: "t-host", tabId: "tab-4" }]);

    closeOn().closeOtherSurfaces(surfaces[1]!);
    await vi.waitFor(() => expect(closes).toHaveLength(3));
    expect(closes.slice(1)).toEqual([{ threadId: "t-host", tabId: "tab-1" }, { threadId: "t-host", tabId: "tab-3" }]);

    closeOn().closeAllSurfaces();
    await vi.waitFor(() => expect(closes).toHaveLength(4));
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

  it("a tab its host reports closed (by its runtime id) leaves the hosted window's panel", () => {
    const { client, closes } = fakeClient();
    panel("tab-9", "tab-10");
    closeHostServedSurfaceOfClosedTab(client as never, "t-host", '["goat2-local","t-host",null,"tab-9"]');
    const ids = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map((s) => s.id);
    expect(ids).toEqual(["browser:tab-10", "files"]);
    expect(closes).toEqual([]);
  });

  it("a refused close brings the tab back with the reason, unless its host already reported it closed", async () => {
    const message = "The person at that machine controls this browser tab, so it stays open.";
    const refuse = async (): Promise<Answer> => ({ ok: false, error: { code: "conflict", reason: "not_in_control", message } });
    const toasts = vi.spyOn(toastManager, "add");
    try {
      const refused = fakeClient(refuse);
      const surfaces = panel("tab-1");
      terminalSurfaceCloses(ref, null, (closed) => void closeHostBrowserTabs(refused.client as never, ref, closed, false)).closeSurface(surfaces[0]!);
      await vi.waitFor(() =>
        expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map((s) => s.id)).toContain("browser:tab-1"),
      );
      expect(toasts).toHaveBeenCalledWith(expect.objectContaining({ type: "error", description: message }));

      // The close is still waiting when the host reports the tab closed: its late refusal brings back nothing.
      toasts.mockClear();
      let release!: () => void;
      const late = fakeClient(() => new Promise<Answer>((resolve) => (release = () => void resolve({ ok: false, error: { code: "unavailable", reason: "not_available", message: "late" } }))));
      const current = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces;
      const closing = closeHostBrowserTabs(late.client as never, ref, current.filter((s) => s.id === "browser:tab-1"), false);
      useRightPanelStore.getState().closeSurface(ref, "browser:tab-1");
      await vi.waitFor(() => expect(late.closes).toHaveLength(1));
      closeHostServedSurfaceOfClosedTab(late.client as never, "t-host", "tab-1");
      release();
      await closing;
      expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map((s) => s.id)).not.toContain("browser:tab-1");
      expect(toasts).not.toHaveBeenCalled();
    } finally {
      toasts.mockRestore();
    }
  });

  it("a close action that changed nothing (its anchor tab already gone) closes nothing on the host", async () => {
    const { client, closes } = fakeClient();
    const surfaces = panel("tab-a", "tab-b");
    const closes$ = terminalSurfaceCloses(ref, null, (closed) => void closeHostBrowserTabs(client as never, ref, closed, false));
    // The tab menu was opened on tab-a; the owner closed tab-a meanwhile; then "Close others" runs on it.
    useRightPanelStore.getState().closeSurface(ref, "browser:tab-a");
    closes$.closeOtherSurfaces(surfaces[0]!);
    for (let tick = 0; tick < 10; tick += 1) await Promise.resolve();
    expect(closes).toEqual([]);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map((s) => s.id)).toContain("browser:tab-b");
  });

  it("a complete list settles a waiting close only of a tab the panel showed when the list began", async () => {
    let releaseFirst!: () => void;
    let calls = 0;
    const { client, closes } = fakeClient(() => (++calls === 1 ? new Promise<Answer>((resolve) => (releaseFirst = () => resolve({ ok: true, value: {} }))) : Promise.resolve({ ok: true, value: {} })));
    panel("tab-a", "tab-b");
    const shownBefore = useRightPanelStore.getState().byThreadKey;
    const surfaces = panel("tab-new").filter((s) => s.kind === "preview");
    const done = closeHostBrowserTabs(client as never, ref, surfaces, false);
    for (const surface of surfaces) useRightPanelStore.getState().closeSurface(ref, surface.id);
    await vi.waitFor(() => expect(closes).toHaveLength(1));
    dropUnlistedHostTabs(client as never, "t-host", () => false, shownBefore, false);
    releaseFirst();
    await done;
    // tab-b is gone on the host. tab-new may be newer than the list: its close still goes out.
    expect(closes).toEqual([{ threadId: "t-host", tabId: "tab-a" }, { threadId: "t-host", tabId: "tab-new" }]);
  });

  it("a queued close whose tab its host reported closed is not sent and never comes back", async () => {
    const toasts = vi.spyOn(toastManager, "add");
    try {
      let releaseFirst!: () => void;
      let calls = 0;
      const { client, closes } = fakeClient(() => {
        calls += 1;
        return calls === 1
          ? new Promise<Answer>((resolve) => (releaseFirst = () => resolve({ ok: true, value: {} })))
          : Promise.resolve({ ok: false, error: { code: "unavailable", reason: "not_available", message: "late" } });
      });
      const surfaces = panel("tab-a", "tab-b");
      const done = closeHostBrowserTabs(client as never, ref, surfaces.filter((s) => s.kind === "preview"), false);
      useRightPanelStore.getState().closeSurface(ref, "browser:tab-a");
      useRightPanelStore.getState().closeSurface(ref, "browser:tab-b");
      await vi.waitFor(() => expect(closes).toHaveLength(1));
      // tab-b waits behind tab-a when its host reports it closed.
      closeHostServedSurfaceOfClosedTab(client as never, "t-host", '["goat2-local","t-host",null,"tab-b"]');
      releaseFirst();
      await done;
      expect(closes).toEqual([{ threadId: "t-host", tabId: "tab-a" }]);
      expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces.map((s) => s.id)).not.toContain("browser:tab-b");
      expect(toasts).not.toHaveBeenCalled();
    } finally {
      toasts.mockRestore();
    }
  });
});
