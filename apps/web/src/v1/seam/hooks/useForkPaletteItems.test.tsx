// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import { OfflineTransport } from "../../../host/transport.ts";
import type { CommandPaletteActionItem } from "../../components/CommandPalette.logic.ts";
import { goatBotPaletteItems } from "../components/goatBot/goatBotPaletteItems.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment.ts";
import {
  clearPalettePortStateForTests,
  installPalettePort,
  type PaletteBotEntry,
} from "../goat2/palette/palettePort.ts";
import { useForkPaletteItems } from "./useForkPaletteItems.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    projectId: "proj-1",
    sideChatOf: undefined,
    workspace: null,
    ...overrides,
  };
}

describe("goatBotPaletteItems parity with GOAT 1", () => {
  afterEach(() => {
    clearPalettePortStateForTests();
  });

  it("places main bot in default actions and member bots in search, invoking openBot", async () => {
    const openBot = vi.fn();
    installPalettePort({
      browse: async () => ({ error: { message: "unused" } }),
      openProjectFolder: async () => ({ error: "unused" }),
      cards: () => ({}),
      openThread: () => {},
      openNewThread: () => {},
      openBot,
      projectsUnavailable: () => null,
      searcher: null,
      connected: true,
      bots: [],
    });

    const bots: ReadonlyArray<PaletteBotEntry> = [
      { botId: "main", name: "GOAT", purpose: "Personal assistant", role: "main", threadId: "t-main" },
      { botId: "reviewer", name: "Reviewer", purpose: "PR reviews", role: "member", threadId: "t-rev" },
      { botId: "ops", name: "Ops", purpose: "", role: "member", threadId: "t-ops" },
    ];

    const result = goatBotPaletteItems(bots, () => {});
    expect(result.actions).toHaveLength(1);
    expect(result.actions[0]?.value).toBe("action:goat-bot");
    expect(result.actions[0]?.title).toBe("Open GOAT");
    expect(result.search.map((item) => item.value)).toEqual([
      "action:goat-bot:reviewer",
      "action:goat-bot:ops",
    ]);
    expect(result.search.map((item) => item.title)).toEqual(["Open Reviewer", "Open Ops"]);

    await result.actions[0]!.run();
    await result.search[0]!.run();
    expect(openBot).toHaveBeenNthCalledWith(1, "main");
    expect(openBot).toHaveBeenNthCalledWith(2, "reviewer");
  });
});

describe("useForkPaletteItems parity with GOAT 1 & host fork_thread command", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    clearPalettePortStateForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    clearPalettePortStateForTests();
    vi.restoreAllMocks();
  });

  it("offers fork in current workspace and new worktree, calls fork_thread, and opens the forked thread", async () => {
    const world = demoWorld();
    const card = makeCard("t-fork-src", {
      workspace: {
        branch: "feat/search",
        worktreePath: "/tmp/wt/search",
        preparation: null,
      } as ThreadCard["workspace"],
    });
    world.threads[card.id] = { card, lines: [] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command").mockResolvedValue({
      type: "command_result",
      ok: true,
      value: { threadId: "t-forked-new" },
    });

    const opened: string[] = [];
    installPalettePort({
      browse: async () => ({ error: { message: "unused" } }),
      openProjectFolder: async () => ({ error: "unused" }),
      cards: () => ({ [card.id]: card }),
      openThread: (id) => opened.push(id),
      openNewThread: () => {},
      openBot: () => {},
      projectsUnavailable: () => null,
      searcher: null,
      connected: true,
      bots: [],
    });

    let items: ReadonlyArray<CommandPaletteActionItem> = [];
    function Harness() {
      items = useForkPaletteItems({
        environmentId: GOAT2_ENVIRONMENT_ID,
        id: ThreadId.make(card.id),
      });
      return null;
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness),
        }),
      );
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    expect(items).toHaveLength(2);
    expect(items[0]?.title).toBe("Fork thread in same worktree");
    expect(items[0]?.disabled).toBeUndefined();
    expect(items[1]?.title).toBe("Fork thread in new worktree");

    await act(async () => {
      await items[0]!.run();
    });
    expect(commandSpy).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-fork-src",
    });
    expect(opened).toEqual(["t-forked-new"]);

    await act(async () => {
      await items[1]!.run();
    });
    expect(commandSpy).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-fork-src",
      worktree: { includeUncommitted: true },
    });
    expect(opened).toEqual(["t-forked-new", "t-forked-new"]);
  });

  it("hides fork for side chats and disables fork when disconnected", async () => {
    const offlineClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const normalCard = makeCard("t-normal", { projectId: null });
    const sideCard = makeCard("t-side", { sideChatOf: "t-normal" });

    installPalettePort({
      browse: async () => ({ error: { message: "unused" } }),
      openProjectFolder: async () => ({ error: "unused" }),
      cards: () => ({ [normalCard.id]: normalCard, [sideCard.id]: sideCard }),
      openThread: () => {},
      openNewThread: () => {},
      openBot: () => {},
      projectsUnavailable: () => null,
      searcher: null,
      connected: false,
      bots: [],
    });

    let items: ReadonlyArray<CommandPaletteActionItem> = [];
    function Harness({ threadId }: { threadId: string }) {
      items = useForkPaletteItems({
        environmentId: GOAT2_ENVIRONMENT_ID,
        id: ThreadId.make(threadId),
      });
      return null;
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client: offlineClient, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness, { threadId: "t-side" }),
        }),
      );
    });
    expect(items).toEqual([]);

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client: offlineClient, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness, { threadId: "t-normal" }),
        }),
      );
    });
    expect(items).toHaveLength(1);
    expect(items[0]?.title).toBe("Fork thread");
    expect(items[0]?.disabled).toBe(true);
  });
});
