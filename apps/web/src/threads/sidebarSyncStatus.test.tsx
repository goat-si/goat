// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  SIDEBAR_UPDATING_GRACE_MS,
  resolveRawSidebarSyncStatus,
  useSidebarSyncStatus,
  type SidebarSyncStatusInput,
} from "./sidebarSyncStatus.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("resolveRawSidebarSyncStatus", () => {
  it("returns null when local host cards are caught up and not from cache", () => {
    expect(resolveRawSidebarSyncStatus({ connection: "open", localCardsCaughtUp: true, fromCache: false })).toBeNull();
    expect(resolveRawSidebarSyncStatus({ connection: "connecting", localCardsCaughtUp: true, fromCache: false })).toBeNull();
    expect(resolveRawSidebarSyncStatus({ connection: "closed", localCardsCaughtUp: true, fromCache: false })).toBeNull();
  });

  it("returns updating when local host is not caught up or still showing cache while connected/connecting", () => {
    expect(resolveRawSidebarSyncStatus({ connection: "open", localCardsCaughtUp: false, fromCache: false })).toBe("updating");
    expect(resolveRawSidebarSyncStatus({ connection: "connecting", localCardsCaughtUp: false, fromCache: false })).toBe("updating");
    expect(resolveRawSidebarSyncStatus({ connection: "open", localCardsCaughtUp: true, fromCache: true })).toBe("updating");
  });

  it("returns disconnected when connection is closed and local cards are unsynced or from cache", () => {
    expect(resolveRawSidebarSyncStatus({ connection: "closed", localCardsCaughtUp: false, fromCache: false })).toBe("disconnected");
    expect(resolveRawSidebarSyncStatus({ connection: "closed", localCardsCaughtUp: true, fromCache: true })).toBe("disconnected");
  });
});

describe("useSidebarSyncStatus", () => {
  function mountHook(initial: SidebarSyncStatusInput) {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    let current: ReturnType<typeof useSidebarSyncStatus> = null;
    function Harness(props: SidebarSyncStatusInput) {
      current = useSidebarSyncStatus(props);
      return createElement("span", { "data-status": current ?? "none" }, current ?? "none");
    }
    act(() => root.render(createElement(Harness, initial)));
    return {
      get: () => current,
      update: (next: SidebarSyncStatusInput) => act(() => root.render(createElement(Harness, next))),
      unmount: () => act(() => root.unmount()),
    };
  }

  it("suppresses transient local unsynced blips shorter than the grace window", () => {
    vi.useFakeTimers();
    const h = mountHook({ connection: "open", localCardsCaughtUp: true, fromCache: false });
    expect(h.get()).toBeNull();

    h.update({ connection: "open", localCardsCaughtUp: false, fromCache: false });
    expect(h.get()).toBeNull();

    act(() => vi.advanceTimersByTime(SIDEBAR_UPDATING_GRACE_MS - 1));
    expect(h.get()).toBeNull();

    // Catches up right before the grace threshold: never flashed.
    h.update({ connection: "open", localCardsCaughtUp: true, fromCache: false });
    act(() => vi.advanceTimersByTime(SIDEBAR_UPDATING_GRACE_MS * 2));
    expect(h.get()).toBeNull();

    h.unmount();
  });

  it("stays silent across a rapid blink storm of short unsynced cycles", () => {
    vi.useFakeTimers();
    const h = mountHook({ connection: "open", localCardsCaughtUp: true, fromCache: false });

    for (let i = 0; i < 10; i++) {
      h.update({ connection: "open", localCardsCaughtUp: false, fromCache: false });
      act(() => vi.advanceTimersByTime(150));
      expect(h.get()).toBeNull();
      h.update({ connection: "open", localCardsCaughtUp: true, fromCache: false });
      act(() => vi.advanceTimersByTime(150));
      expect(h.get()).toBeNull();
    }

    h.unmount();
  });

  it("shows updating once unsynced persists past the grace window and clears immediately on catch-up", () => {
    vi.useFakeTimers();
    const h = mountHook({ connection: "connecting", localCardsCaughtUp: false, fromCache: true });
    expect(h.get()).toBeNull();

    // Moving from connecting -> open while still unsynced must NOT reset the grace timer.
    act(() => vi.advanceTimersByTime(500));
    h.update({ connection: "open", localCardsCaughtUp: false, fromCache: true });
    expect(h.get()).toBeNull();

    act(() => vi.advanceTimersByTime(SIDEBAR_UPDATING_GRACE_MS - 500));
    expect(h.get()).toBe("updating");

    // Clears immediately once caught up.
    h.update({ connection: "open", localCardsCaughtUp: true, fromCache: false });
    expect(h.get()).toBeNull();

    h.unmount();
  });

  it("shows disconnected immediately and avoids flashing updating on fast reconnect", () => {
    vi.useFakeTimers();
    const h = mountHook({ connection: "open", localCardsCaughtUp: false, fromCache: false });
    act(() => vi.advanceTimersByTime(200));
    expect(h.get()).toBeNull();

    // Drop to closed cancels pending updating timer and shows disconnected immediately.
    h.update({ connection: "closed", localCardsCaughtUp: false, fromCache: false });
    expect(h.get()).toBe("disconnected");

    // Reconnecting clears disconnected immediately and waits for grace before showing updating.
    h.update({ connection: "connecting", localCardsCaughtUp: false, fromCache: false });
    expect(h.get()).toBeNull();
    act(() => vi.advanceTimersByTime(150));
    expect(h.get()).toBeNull();
    h.update({ connection: "open", localCardsCaughtUp: true, fromCache: false });
    act(() => vi.advanceTimersByTime(SIDEBAR_UPDATING_GRACE_MS));
    expect(h.get()).toBeNull();

    h.unmount();
  });

  it("resets grace window cleanly across updating (shown) -> disconnected -> updating transitions", () => {
    vi.useFakeTimers();
    const h = mountHook({ connection: "open", localCardsCaughtUp: false, fromCache: false });
    act(() => vi.advanceTimersByTime(SIDEBAR_UPDATING_GRACE_MS));
    expect(h.get()).toBe("updating");

    // Connection drops after updating was already visible.
    h.update({ connection: "closed", localCardsCaughtUp: false, fromCache: false });
    expect(h.get()).toBe("disconnected");

    // Reconnecting starts a fresh grace window instead of flashing stale updatingReady=true.
    h.update({ connection: "connecting", localCardsCaughtUp: false, fromCache: false });
    expect(h.get()).toBeNull();
    act(() => vi.advanceTimersByTime(SIDEBAR_UPDATING_GRACE_MS - 1));
    expect(h.get()).toBeNull();
    act(() => vi.advanceTimersByTime(1));
    expect(h.get()).toBe("updating");

    h.unmount();
  });
});

describe("ThreadMode sidebar sync status placement and remote replay isolation", () => {
  it("relocates the sidebar sync status below the scrollable list and ignores remote machinesReplaying", () => {
    const source = fs.readFileSync(path.resolve(import.meta.dirname, "ThreadMode.tsx"), "utf8");

    // Selector keeps cardsSettled for opening/R-D, and exposes localCardsCaughtUp for sidebar status.
    expect(source).toContain("cardsCaughtUp: cardsSettled(s.state)");
    expect(source).toContain("localCardsCaughtUp: s.state.cardsCaughtUp");
    expect(source).toContain("useSidebarSyncStatus({");

    // Must NOT render UpdatingLine inside ThreadSidebarCol's top slot above Search.
    const topMatch = source.match(/<P\.ThreadSidebarCol[\s\S]*?top=\{<>([\s\S]*?)<\/>\}/);
    expect(topMatch).not.toBeNull();
    expect(topMatch![1]).not.toContain("UpdatingLine");

    // Must render the quiet sync footer after the scrollable list so Search/Priority/rows never shift.
    const listIdx = source.indexOf('data-thread-sidebar-list=""');
    const footerIdx = source.indexOf("data-sidebar-sync-status=");
    expect(listIdx).toBeGreaterThan(-1);
    expect(footerIdx).toBeGreaterThan(listIdx);
  });
});
