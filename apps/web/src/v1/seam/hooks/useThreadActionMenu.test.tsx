// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment.ts";
import { V1I18n } from "../goat2/i18n.tsx";
import { RenameThreadDialogHost } from "../goat2/RenameThreadDialog.tsx";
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
  };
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

    const menu = readMenuRef?.();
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

    const menu = readMenuRef?.();
    expect(menu).not.toBeNull();
    const ids = menu?.items.map((item) => item.id) ?? [];
    expect(ids).toContain("pin");
    expect(ids).toContain("rename");
    expect(ids).toContain("archive");
    const details: Record<string, string> = { pin: "Can't pin threads on Mac Studio yet.", settle: "Can't mark threads done on Mac Studio yet.", snooze: "Can't snooze threads on Mac Studio yet.", rename: "Can't rename threads on Mac Studio yet.", "regenerate-title": "Can't regenerate thread titles on Mac Studio yet.", "auto-settle": "Can't change auto-settle behavior on Mac Studio yet.", archive: "Can't archive threads on Mac Studio yet.", delete: "Can't delete threads on Mac Studio yet." };
    for (const item of menu!.items.filter((entry) => entry.id in details)) {
      expect(item.disabled, item.id).toBe(true);
      expect(item.detail, item.id).toBe(details[item.id]);
    }
    expect(menu!.items.find((item) => item.id === "mark-unread")?.disabled).not.toBe(true);

    await act(async () => {
      for (const id of ["pin", "settle", "snooze:custom", "rename", "regenerate-title", "auto-settle:disabled", "archive", "delete"] as const) await menu?.run(id);
    });
    expect(commandSpy).not.toHaveBeenCalled();
  });
});
