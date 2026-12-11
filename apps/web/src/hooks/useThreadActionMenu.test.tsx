// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { V1I18n } from "../i18n.tsx";
import { RenameThreadDialogHost } from "../RenameThreadDialog.tsx";
import { useThreadActionMenu, type ThreadActionMenuResult } from "./useThreadActionMenu.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    title: "Original title",
    sideChatOf: undefined,
    ...overrides,
  } as unknown as ThreadCard;
}

describe("useThreadActionMenu Command Palette actions & remote thread support", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    vi.restoreAllMocks();
  });

  it("enables Rename thread in Command Palette and dispatches rename_thread via RenameThreadDialogHost", async () => {
    const world = demoWorld();
    const card = makeCard("t-rename-palette");
    world.threads[card.id] = { card, lines: [] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");

    let readMenuRef: (() => ThreadActionMenuResult | null) | null = null;
    function Harness() {
      const { readMenu } = useThreadActionMenu({
        threadRef: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.id)),
        projectCwd: "/repo",
      });
      readMenuRef = readMenu;
      return createElement(RenameThreadDialogHost);
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, { children: createElement(Harness) }),
        }),
      );
      await new Promise((r) => setTimeout(r, 25));
    });

    const menu = (readMenuRef as (() => ThreadActionMenuResult | null) | null)?.();
    expect(menu).not.toBeNull();
    const renameItem = menu?.items.find((item) => item.id === "rename");
    expect(renameItem).toBeDefined();
    expect(renameItem?.disabled ?? false).toBe(false);

    let runPromise: Promise<void> | undefined;
    await act(async () => {
      runPromise = menu?.run("rename");
      await Promise.resolve();
    });

    const input = document.querySelector<HTMLInputElement>("[data-rename-thread-input]");
    expect(input).not.toBeNull();
    expect(input?.value).toBe("Original title");

    const nativeValueSetter = Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set;
    await act(async () => {
      nativeValueSetter?.call(input, "Refactored title");
      input?.dispatchEvent(new Event("input", { bubbles: true }));
    });

    const form = input?.closest("form");
    await act(async () => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      await runPromise;
    });

    expect(commandSpy).toHaveBeenCalledWith({
      type: "rename_thread",
      threadId: "t-rename-palette",
      title: "Refactored title",
    });
    expect(document.querySelector("[data-rename-thread-dialog]")).toBeNull();
  });

  it("disables host actions for remote linked-peer threads and refuses direct invocation", async () => {
    const world = demoWorld();
    const remoteCard = makeCard("t-remote-peer", {
      machine: { nodeId: "node-mac-studio", name: "Mac Studio" },
    });
    world.threads[remoteCard.id] = { card: remoteCard, lines: [] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");

    const remoteEnvId = EnvironmentId.make("peer:node-mac-studio");
    let readMenuRef: (() => ThreadActionMenuResult | null) | null = null;
    function Harness() {
      const { readMenu } = useThreadActionMenu({
        threadRef: scopeThreadRef(remoteEnvId, ThreadId.make(remoteCard.id)),
        projectCwd: "/remote/repo",
      });
      readMenuRef = readMenu;
      return null;
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, { children: createElement(Harness) }),
        }),
      );
      await new Promise((r) => setTimeout(r, 25));
    });

    const menu = (readMenuRef as (() => ThreadActionMenuResult | null) | null)?.();
    expect(menu).not.toBeNull();
    const ids = menu?.items.map((item) => item.id) ?? [];
    expect(ids).toContain("pin");
    expect(ids).toContain("rename");
    expect(ids).toContain("archive");
    for (const item of menu!.items.filter((entry) => ["pin", "settle", "snooze", "rename", "regenerate-title", "auto-settle"].includes(entry.id))) {
      expect(item.disabled, item.id).toBe(true);
      expect(item.detail).toBe(`${item.label} on Mac Studio needs a newer GOAT 2 on this machine`);
    }
    expect(menu!.items.find((item) => item.id === "mark-unread")?.disabled).not.toBe(true);
    // Archive and delete run on the thread's machine (HostClient sends them with it; remoteThreadOps.test.ts).
    for (const id of ["archive", "delete"]) expect(menu!.items.find((item) => item.id === id)?.disabled, id).not.toBe(true);

    await act(async () => {
      for (const id of ["pin", "settle", "snooze:custom", "rename", "regenerate-title", "auto-settle:disabled"] as const) await menu?.run(id);
    });
    expect(commandSpy).not.toHaveBeenCalled();
  });

  it("says a remote action waits for host status while the flags are unknown, and not connected while the host is away", async () => {
    const remoteCard = makeCard("t-remote-unknown", { machine: { nodeId: "node-mac-studio", name: "Mac Studio" } });
    const remoteEnvId = EnvironmentId.make("peer:node-mac-studio");
    const remoteIds = ["pin", "settle", "rename", "regenerate-title"];
    async function menuFor(connect: "open" | "never") {
      const world = demoWorld();
      world.threads[remoteCard.id] = { card: remoteCard, lines: [] };
      const client = new HostClient(new FakeHost(world, { connect }), { outbox: memoryStorage(), cache: null, demo: null });
      vi.spyOn(client, "remoteThreadCommands").mockReturnValue(null);
      vi.spyOn(client, "remoteSideChatFork").mockReturnValue(null);
      if (connect === "never") vi.spyOn(client, "getSnapshot").mockReturnValue({ ...client.getSnapshot(), state: { ...client.getSnapshot().state, cards: { [remoteCard.id]: remoteCard } } } as never);
      let readMenuRef: (() => ThreadActionMenuResult | null) | null = null;
      function Harness() {
        readMenuRef = useThreadActionMenu({ threadRef: scopeThreadRef(remoteEnvId, ThreadId.make(remoteCard.id)), projectCwd: "/remote/repo" }).readMenu;
        return null;
      }
      await act(async () => {
        root.render(createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, { children: createElement(Harness) }),
        }));
      });
      // Wait on the condition (the card reached the menu), never a fixed time.
      await vi.waitFor(() => expect((readMenuRef as (() => ThreadActionMenuResult | null) | null)?.(), connect).not.toBeNull());
      const menu = (readMenuRef as (() => ThreadActionMenuResult | null) | null)?.();
      return menu!.items.filter((item) => remoteIds.includes(item.id));
    }
    for (const item of await menuFor("open")) {
      expect(item.disabled, item.id).toBe(true);
      expect(item.detail).toBe(`${item.label} on Mac Studio waits for GOAT 2 on this machine to report what it forwards`);
    }
    const away = await menuFor("never");
    expect(away.length).toBeGreaterThan(0);
    for (const item of away) {
      expect(item.disabled, item.id).toBe(true);
      expect(item.detail, item.id).toBe("Not connected to GOAT host.");
    }
  });
});
