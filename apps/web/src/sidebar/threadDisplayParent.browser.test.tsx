import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { HostClient } from "../host/client.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { dismissContextMenu } from "../contextMenuFallback.ts";
import { resetLaunchGroupSession } from "../components/sidebar/useLaunchGroups.ts";
import { resetLaunchGroupShowMore } from "./launchGroupShowMore.ts";
import { V1I18n } from "../i18n.tsx";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";
import { ThreadSidebarHeader } from "./ThreadSidebarHeader.tsx";

const noop = () => {};
const now = Date.parse("2026-12-14T05:00:00Z");
function ActivityList({ client, items, activeThreadId, projects = [] }: {
  client: HostClient;
  items: Record<string, ThreadCard>;
  activeThreadId: string | null;
  projects?: Project[];
}) {
  return (
      <HostProvider value={{ client, now: () => new Date(now), desktop: false, build: null }}>
        <V1I18n>
          <ThreadSidebarHeader projects={projects} onOpenThread={noop} onNewThread={noop} />
          <ThreadSidebarList
            cards={items} activeThreadId={activeThreadId} providers={null} projects={projects} sidebarView="activity"
            foldOpen={false} onFoldOpenChange={noop} snoozedOpen={false} onSnoozedOpenChange={noop}
            onOpenThread={noop} onPin={noop} onUnpin={noop} onReorderPinned={async () => true}
            onRename={noop} onSettle={noop} onUnsettle={noop} onSnooze={noop} onUnsnooze={noop}
            onSetAutoSettle={noop} onArchive={noop} onRegenerateTitle={noop} onDelete={noop}
            onError={noop} onMarkRead={async () => true}
          />
        </V1I18n>
      </HostProvider>
  );
}

function scaleCards() {
  const cards: Record<string, ThreadCard> = {};
  const add = (id: string, title: string, parent?: string) => {
    const card = blankCard(id, "user", title, new Date(now - order++ * 60000).toISOString(), {
      botId: null, parent: null, model: "gpt-6", cwd: "/work/goat2",
    });
    cards[id] = {
      ...card,
      ...(parent ? { launchedBy: {
        kind: "launch" as const, threadId: parent, environmentId: null, environmentLabel: null,
        threadTitle: cards[parent]!.title, via: "thread_launch" as const,
      } } : { status: "running" as const, activeRunId: "run-" + id }),
    };
  };
  let order = 0;
  add("goat", "GOAT2GOAT");
  add("grok", "Grok Bot 조작 테스트");
  const children = ["Check Korean input", "Replay a conversation", "Verify bot controls", "Review tool calls", "Test model selection"];
  for (let i = 0; i < 191; i++) add("bot-" + i, children[i] ?? "Bot scenario " + i, "grok");
  const launches = ["Sync provider settings", "Read launch history", "Review sidebar navigation", "Inspect remote sessions", "Compare release builds"];
  for (let i = 0; i < 1119; i++) add("launch-" + i, launches[i] ?? "Launch " + i, "goat");
  for (let i = 0; i < 188; i++) add("other-" + i, "Workspace task " + (i + 1));
  return cards;
}

it("moves one 191-child group in a 1,500-card sidebar", async () => {
  await page.viewport(660, 820);
  localStorage.removeItem("goat:sidebar:launch-groups-expanded");
  resetLaunchGroupSession();
  resetLaunchGroupShowMore();
  const host = document.createElement("aside");
  host.setAttribute("data-v1", "");
  host.style.cssText = "width:320px;height:100vh;display:flex;flex-direction:column;background:var(--surface-sidebar)";
  document.body.append(host);
  const root = createRoot(host);
  const cards = scaleCards();
  const world = demoWorld();
  for (const id of Object.keys(world.threads)) delete world.threads[id];
  for (const card of Object.values(cards)) world.threads[card.id] = { card, lines: [] };
  const fake = new FakeHost(world);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const restore = __setClientSettingsForTests(DEFAULT_CLIENT_SETTINGS);
  function render(items: Record<string, ThreadCard>, active: string | null = null) {
    flushSync(() => root.render(<ActivityList client={client} items={items} activeThreadId={active} />));
  }
  const toggle = (id: string) => host.querySelector<HTMLButtonElement>('[data-launch-group$=":' + id + '"] > button');
  async function capture(state: string) {
    for (const theme of ["light", "dark"]) {
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      await document.fonts.ready;
      await new Promise(requestAnimationFrame);
      await page.screenshot({ ...(state === "menu" ? {} : { element: host }), path: "../../../.vitest/display-" + state + "-" + theme + ".png" });
    }
  }
  const row = (id: string) => host.querySelector<HTMLElement>('[data-sidebar-row$=":' + id + '"]');
  async function menuItem(label: string) {
    const source = row("grok")!;
    const y = source.getBoundingClientRect().top + 12;
    source.dispatchEvent(new PointerEvent("pointerdown", { button: 2, bubbles: true }));
    source.dispatchEvent(new MouseEvent("contextmenu", { clientX: 308, clientY: y, bubbles: true }));
    return vi.waitFor(() => {
      const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => el.textContent?.includes(label));
      expect(item).toBeDefined();
      return item!;
    });
  }
  try {
    expect(Object.keys(cards)).toHaveLength(1500);
    render(cards);
    await vi.waitFor(() => expect(toggle("grok")).toBeTruthy());
    await capture("before");
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    await userEvent.click(await menuItem("Move under thread"));
    const field = await vi.waitFor(() => {
      const input = document.querySelector<HTMLInputElement>("[data-thread-parent-picker] input");
      expect(input).toBeTruthy();
      return input!;
    });
    await userEvent.type(field, "GOAT2GOAT");
    await userEvent.keyboard("{Enter}");
    const moved = world.threads.grok!;
    await vi.waitFor(() => expect(moved.card.organizedParentThreadId).toBe("goat"));
    expect(moved.lines).toHaveLength(1);
    render({ ...cards, grok: moved.card });
    await vi.waitFor(() => expect(toggle("grok")).toBeNull());
    await userEvent.click(toggle("goat")!);
    await vi.waitFor(() => expect(toggle("grok")?.textContent).toContain("191 threads"));
    render({ ...cards, grok: moved.card }, "grok");
    await capture("nested");
    await userEvent.click(toggle("grok")!);
    await vi.waitFor(() => expect(row("bot-0")).toBeTruthy());
    expect(host.querySelectorAll("[data-sidebar-row]").length).toBeLessThan(100);
    await capture("expanded");
    await userEvent.click(toggle("grok")!);
    await vi.waitFor(() => expect(row("bot-0")).toBeNull());
    const top = await menuItem("Move to top level");
    await capture("menu");
    await userEvent.click(top);
    await vi.waitFor(() => expect(moved.card.organizedParentThreadId).toBeNull());
    expect(moved.lines).toHaveLength(2);
    render({ ...cards, grok: moved.card });
    await userEvent.click(toggle("goat")!);
    await vi.waitFor(() => expect(toggle("grok")?.textContent).toContain("191 threads"));
    expect(toggle("goat")?.textContent).toContain("1119 threads");
    await userEvent.dragAndDrop(row("grok")!, row("goat")!);
    await vi.waitFor(() => expect(moved.card.organizedParentThreadId).toBe("goat"));
    expect(moved.lines).toHaveLength(3);
  } finally {
    dismissContextMenu();
    root.unmount();
    client.close();
    host.remove();
    restore[Symbol.dispose]();
    document.documentElement.classList.remove("dark");
    document.documentElement.style.colorScheme = "";
  }
});
