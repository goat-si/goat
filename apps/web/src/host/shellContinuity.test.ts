// @vitest-environment jsdom
import { expect, it } from "vitest";
import { HostClient } from "./client.ts";
import { localStorageCache } from "./client/cache.ts";
import { memoryStorage } from "./outbox.ts";
import { BotChatTestTransport } from "../bot-home/botChatTestHarness.tsx";
import type { Project } from "@goat2/contracts-rs";

it("keeps only sidebar labels at construction, never scripts, and drops them on live empty", () => {
  const cache = localStorageCache("test.shell", 0);
  const open = () => {
    const transport = new BotChatTestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache, demo: null });
    const send = (projects: Project[]) => {
      const subId = transport.sent.find((f) => f.type === "subscribe_projects")!.subId;
      transport.emit({ type: "projects", subId, projects });
    };
    return { client, send };
  };
  const a = open();
  a.client.watchProjects(() => {});
  a.send([{ id: "p", title: "Reports", workspaceRoot: "/reports", scripts: [{ name: "private-script" }] } as Project]);
  a.client.close();
  const b = open();
  try {
    expect(b.client.sidebarProjects?.map((row) => row.title)).toEqual(["Reports"]);
    expect(localStorage.getItem("test.shell")).not.toContain("private-script");
    const live: Project[][] = [];
    b.client.watchProjects((feed) => live.push([...feed.projects]));
    expect(live).toEqual([]);
    b.send([]);
    expect(live).toEqual([[]]);
    expect(b.client.sidebarProjects).toEqual([]);
  } finally {
    b.client.close();
    cache.clear?.();
  }
});

it("keeps transcript prose without projecting private request summaries on a cold timeline", async () => {
  const { act, createElement } = await import("react");
  const { createRoot } = await import("react-dom/client");
  const { HostProvider, useThreadView } = await import("./HostProvider.tsx");
  const { demoWorld } = await import("./demoWorld.ts");
  const { OfflineTransport } = await import("./transport.ts");
  const source = demoWorld().threads["t-reviewer"]!;
  const cache = localStorageCache("test.timeline", 0);
  cache.save({ cards: { "t-reviewer": source.card }, bots: {}, lines: { "t-reviewer": source.lines } });
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache, demo: null });
  const container = document.createElement("div");
  const root = createRoot(container);
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  function Preview() { return JSON.stringify(useThreadView("t-reviewer")?.lines); }
  try {
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(Preview) })));
    expect(container.textContent).toContain("Finished reviewing opencodex");
    expect(container.textContent).not.toContain("Merge PR #7712 into main?");
  } finally {
    act(() => root.unmount());
    client.close();
    cache.clear?.();
  }
});
