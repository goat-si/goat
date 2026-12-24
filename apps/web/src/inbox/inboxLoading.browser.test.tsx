import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { V1InboxSidebar } from "../surfaces.shell.ts";
import { setGoat2InboxSource } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("the sidebar is never blank: its rows show while its code loads and stay in place until the host answers", async () => {
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  host.style.cssText = "display:flex;flex-direction:column;width:236px;height:700px";
  document.body.append(host);
  const root = createRoot(host);
  const rowTop = () => host.querySelector("[data-inbox-loading] .goat2-skeleton-bar")!.getBoundingClientRect().top;
  const waiting = () => host.querySelector("[data-inbox-waiting-count]")?.textContent;
  setGoat2InboxSource({ connected: false, waiting: [], cards: {}, threads: {}, loading: true });
  try {
    act(() => root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-06T01:15:00Z") }}>
        <V1InboxSidebar selectedKey={null} onSelectKey={() => {}} query="" onQueryChange={() => {}} filter="all" onFilterChange={() => {}} skipOrder={[]} />
      </HostProvider>,
    ));
    expect(host.querySelector("[data-inbox-sidebar-pending] [data-inbox-loading]")).not.toBeNull();
    const before = rowTop();
    await vi.waitFor(async () => {
      await act(async () => {});
      expect(host.querySelector("[data-inbox-search]")).not.toBeNull();
    }, 10_000);
    expect(waiting()).toBe("Waiting");
    expect(Math.abs(rowTop() - before)).toBeLessThan(1);
    await act(async () => setGoat2InboxSource({ connected: true, waiting: [], cards: {}, threads: {}, inbox: { loaded: true, items: [], unavailable: null } }));
    expect(waiting()).toBe("Waiting (0)");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.close();
    setGoat2InboxSource(null);
  }
});
