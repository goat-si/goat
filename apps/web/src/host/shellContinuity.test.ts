// @vitest-environment jsdom
import { expect, it } from "vitest";
import { HostClient, localStorageCache } from "./client.ts";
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
