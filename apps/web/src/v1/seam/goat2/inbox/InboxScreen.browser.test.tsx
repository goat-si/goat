import { act } from "react";
import { createRoot } from "react-dom/client";
import { page } from "vitest/browser";
import { expect, it } from "vitest";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { HostClient } from "../../../../host/client.ts";
import { FakeHost, blankCard } from "../../../../host/fakeHost.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { InboxScreen } from "./InboxScreen.tsx";
import { setGoat2InboxSource } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
it("renders loaded and outdated remote requests at narrow and wide widths in both themes", async () => {
  const wasDark = document.documentElement.classList.contains("dark");
  const colorScheme = document.documentElement.style.colorScheme;
  const machine = { nodeId: "peer", name: "Studio" };
  const base = blankCard("ready", "thread", "Ready request", "2026-12-05T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/tmp" });
  const ready = { ...base, machine, status: "needs_you" as const, openAsks: 1 };
  const old = { ...ready, machine: { nodeId: "old-peer", name: "Laptop" }, id: "old", title: "Older peer", needsYou: { kind: "approval" as const, summary: "Approve deployment" } };
  const key = threadKey(ready.id, machine), oldKey = threadKey(old.id, old.machine);
  setGoat2InboxSource({ connected: true, waiting: [key], unwatched: [oldKey], outdated: [oldKey], cards: { [key]: ready, [oldKey]: old }, threads: { [key]: { caughtUp: true, items: {}, open: [{ type: "request.opened", requestId: "req", runId: "r", itemId: null, kind: "approval", summary: "Approve release", at: base.updatedAt } as never] } } });
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div"); host.setAttribute("data-v1", ""); document.body.append(host);
  const root = createRoot(host);
  try {
  await act(async () => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}><InboxScreen onOpenThread={() => {}} /></HostProvider>));
  for (const theme of ["light", "dark"]) for (const width of [360, 1100]) {
    await page.viewport(width, 800);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    host.style.width = `${width}px`;
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const loaded = host.querySelector("[data-inbox-item]");
    const outdated = host.querySelector("[data-inbox-card]");
    expect(loaded?.textContent).toContain("On Studio");
    expect(outdated?.textContent).toContain("Update GOAT 2 on Laptop");
    expect(outdated?.querySelector("button")).toBeNull();
    expect(host.scrollWidth).toBeLessThanOrEqual(width);
  }
  } finally {
    await act(async () => root.unmount()); host.remove(); client.close(); setGoat2InboxSource(null);
    document.documentElement.classList.toggle("dark", wasDark);
    document.documentElement.style.colorScheme = colorScheme;
  }
});
