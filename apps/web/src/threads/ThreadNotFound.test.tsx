// @vitest-environment jsdom
// #5910: a valid-format link to a thread that exists nowhere opened the new-thread composer ("What do you need done?")
// as if the person had started a thread, so they could type into a context they never chose. A linked id with no card
// now shows a not-found view with explicit ways out once the host says the thread is nowhere; a new thread the person
// starts themselves keeps the composer.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { forgetLinkedThreadKey, markLinkedThreadKey } from "./linkedThreadKeys.ts";
import { ThreadMode } from "./ThreadMode.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false }) as MediaQueryList;
}

const UNKNOWN = "thr_00000000000000000000000000000000";
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const c of cleanups.splice(0)) c();
  forgetLinkedThreadKey(UNKNOWN);
  document.body.innerHTML = "";
});

async function openThread(threadId: string, ready: (container: HTMLElement, client: HostClient) => boolean) {
  const host = new FakeHost(demoWorld());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const setUi = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-13T00:00:00Z"), desktop: true, build: null },
      children: createElement(ThreadMode, { ui: { ...DEFAULT_UI, mode: "threads", threadId, sidebarOpen: false }, setUi, rail: null, lights: null, stamp: null, toggleSidebar: () => {} }),
    }));
  });
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.close(); container.remove(); });
  await vi.waitFor(() => { if (!ready(container, client)) throw new Error("not ready"); });
  await act(async () => {});
  return { container, setUi };
}

describe("a link to a thread that does not exist (#5910)", () => {
  it("shows not-found with explicit ways out, never the new-thread composer", async () => {
    markLinkedThreadKey(UNKNOWN);
    const { container, setUi } = await openThread(UNKNOWN, (c) => c.querySelector("[data-thread-not-found]") !== null);
    const notFound = container.querySelector("[data-thread-not-found]");
    expect(notFound?.textContent).toContain("Thread not found");
    expect(container.textContent).not.toContain("What do you need done");
    expect(container.querySelector("[contenteditable=true]")).toBeNull();
    const start = [...notFound!.querySelectorAll("button")].find((b) => b.textContent === "Start a new thread");
    await act(async () => start!.click());
    expect(setUi).toHaveBeenCalledWith({ threadId: null, nativeAgent: null });
  });

  it("keeps the new-thread canvas for an id the person did not open through a link", async () => {
    const { container } = await openThread(UNKNOWN, (_c, client) => client.getSnapshot().state.cardsCaughtUp);
    expect(container.querySelector("[data-thread-not-found]")).toBeNull();
    expect(container.querySelector("[data-thread-not-found-pending]")).toBeNull();
  });
});
