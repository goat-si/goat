// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { NavigationState } from "@react-navigation/native";
import { describe, expect, it, vi } from "vite-plus/test";
import { resolveRootStackLocations } from "./root-stack-locations";
import {
  POST_PAINT_DEFER_MS,
  useAfterFirstFrameReady,
  usePostPaintReady,
} from "./deferred-startup-coordinators";

describe("resolveRootStackLocations", () => {
  it("deduplicates getPathFromState when no overlay route is presented and resolves underlying workspace when an overlay is open", () => {
    const overlays = new Set(["Pair", "ThreadSettingsSheet"]);
    const isOverlay = (name: string) => overlays.has(name);

    const stateNoOverlay = {
      key: "root",
      index: 1,
      routeNames: ["Home", "Thread"],
      type: "stack",
      stale: false,
      routes: [
        { key: "home-1", name: "Home" },
        { key: "thread-1", name: "Thread" },
      ],
    } as unknown as NavigationState;

    const stateWithOverlay = {
      key: "root",
      index: 2,
      routeNames: ["Home", "Thread", "Pair"],
      type: "stack",
      stale: false,
      routes: [
        { key: "home-1", name: "Home" },
        { key: "thread-1", name: "Thread" },
        { key: "pair-1", name: "Pair" },
      ],
    } as unknown as NavigationState;

    const getPath = vi.fn((s: NavigationState) => {
      const top = s.routes[s.index];
      if (top?.name === "Pair") return "pair";
      if (top?.name === "Thread") return "threads/env-1/t-1";
      return "";
    });

    const single = resolveRootStackLocations(stateNoOverlay, getPath, isOverlay);
    expect(getPath).toHaveBeenCalledTimes(1);
    expect(single).toEqual({
      pathname: "/threads/env-1/t-1",
      workspacePathname: "/threads/env-1/t-1",
      workspaceRouteKey: "thread-1",
    });

    getPath.mockClear();
    const overlaid = resolveRootStackLocations(stateWithOverlay, getPath, isOverlay);
    expect(getPath).toHaveBeenCalledTimes(2);
    expect(overlaid).toEqual({
      pathname: "/pair",
      workspacePathname: "/threads/env-1/t-1",
      workspaceRouteKey: "thread-1",
    });
  });
});

describe("Deferred startup scheduling primitives", () => {
  it("defers 1-frame hooks until rAF fires and cancels cleanly if unmounted early", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const frames = new Map<number, FrameRequestCallback>();
    let seq = 0;
    const raf = vi.fn((cb: FrameRequestCallback) => {
      const id = ++seq;
      frames.set(id, cb);
      return id;
    });
    const caf = vi.fn((id: number) => {
      frames.delete(id);
    });
    vi.stubGlobal("requestAnimationFrame", raf);
    vi.stubGlobal("cancelAnimationFrame", caf);

    function FrameProbe() {
      const ready = useAfterFirstFrameReady();
      return <span data-testid="frame-ready">{ready ? "ready" : "pending"}</span>;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => root.render(<FrameProbe />));
      expect(host.textContent).toBe("pending");
      expect(raf).toHaveBeenCalledTimes(1);

      // Unmount before rAF cancels cleanly.
      act(() => root.unmount());
      expect(caf).toHaveBeenCalledTimes(1);
      expect(frames.size).toBe(0);

      // Fresh mount + flush rAF flips to ready.
      const root2 = createRoot(host);
      act(() => root2.render(<FrameProbe />));
      expect(host.textContent).toBe("pending");
      act(() => {
        for (const cb of [...frames.values()]) cb(16);
        frames.clear();
      });
      expect(host.textContent).toBe("ready");
      act(() => root2.unmount());
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("defers post-paint hooks until POST_PAINT_DEFER_MS elapses and cancels on early unmount", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.useFakeTimers();

    function PostPaintProbe() {
      const ready = usePostPaintReady();
      return <span>{ready ? "ready" : "pending"}</span>;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => root.render(<PostPaintProbe />));
      expect(host.textContent).toBe("pending");

      act(() => vi.advanceTimersByTime(POST_PAINT_DEFER_MS - 1));
      expect(host.textContent).toBe("pending");

      act(() => vi.advanceTimersByTime(1));
      expect(host.textContent).toBe("ready");
      act(() => root.unmount());
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });
});
