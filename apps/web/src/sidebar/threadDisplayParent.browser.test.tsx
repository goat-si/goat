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
import { ThreadContextDragGhost } from "../components/chat/ThreadContextDragGhost.tsx";
import { V1ThreadComposer } from "../composer/V1ThreadComposer.tsx";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";
import { ThreadSidebarHeader } from "./ThreadSidebarHeader.tsx";

const noop = () => {};
const now = Date.parse("2026-12-14T05:00:00Z");
function ActivityList({ client, items, activeThreadId, projects = [], view = "activity" }: {
  view?: "activity" | "projects";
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
            cards={items} activeThreadId={activeThreadId} providers={null} projects={projects} sidebarView={view}
            foldOpen={false} onFoldOpenChange={noop} snoozedOpen={false} onSnoozedOpenChange={noop}
            onOpenThread={noop} onPin={noop} onUnpin={noop} onReorderPinned={async () => true}
            onRename={noop} onSettle={noop} onUnsettle={noop} onSnooze={noop} onUnsnooze={noop}
            onSetAutoSettle={noop} onArchive={noop} onRegenerateTitle={noop} onDelete={noop}
            onError={noop} onMarkThreadsRead={async () => new Set<string>()}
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
    const move = await vi.waitFor(() => {
      const trigger = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => el.textContent?.trim() === "Move");
      expect(trigger).toBeDefined();
      return trigger!;
    });
    await userEvent.hover(move);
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

    // The deferred search view still virtualizes large groups and returns to the list on Escape.
    const search = host.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;
    await userEvent.type(search, "Launch");
    await vi.waitFor(() => expect(host.querySelector("[data-goat2-search-virtualized] [role=option]")).toBeTruthy());
    await userEvent.keyboard("{Escape}");
    await vi.waitFor(() => expect(row("goat")).toBeTruthy());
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

it.each(["zone", "section", "shelf", "project", "space", "row", "cancel", "blur", "pointercancel", "self", "top", "composer"])(
  "routes sidebar drags to %s", async (target) => {
    await page.viewport(560, 510);
    localStorage.removeItem("goat:sidebar:launch-groups-expanded");
    resetLaunchGroupSession();
    resetLaunchGroupShowMore();
    const host = document.createElement("aside");
    host.setAttribute("data-v1", "");
    host.setAttribute("data-sidebar-col", "");
    host.style.cssText = "width:288px;height:100vh;padding:6px 4px;display:flex;flex-direction:column;background:var(--surface-sidebar)";
    if (target === "zone") host.style.width = "168px";
    if (target === "row") host.style.width = "360px";
    document.body.append(host);
    const root = createRoot(host);
    const cards: Record<string, ThreadCard> = {};
    for (const [id, title] of [["parent", "Plan the desktop release"], ["child", "Review keyboard shortcuts"],
      ["other", "Update the changelog"], ["docs", "Publish release notes"]] as const) {
      cards[id] = {
        ...blankCard(id, "user", title, new Date(now - Object.keys(cards).length * 60000).toISOString(), {
          botId: null, parent: null, model: "gpt-6", cwd: "/work/Atlas",
        }),
        status: "running", activeRunId: "run-" + id,
        ...(id === "child" ? { organizedParentThreadId: "parent" } : {}),
      };
    }
    const world = demoWorld();
    for (const id of Object.keys(world.threads)) delete world.threads[id];
    for (const card of Object.values(cards)) world.threads[card.id] = { card, lines: [] };
    const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
    const command = vi.spyOn(client, "command");
    const restore = __setClientSettingsForTests(DEFAULT_CLIENT_SETTINGS);
    const drops = vi.fn();
    const render = () => flushSync(() => root.render(<>
      <ActivityList client={client} items={{ ...cards, child: world.threads.child!.card }} activeThreadId="child"
        view={target === "project" ? "projects" : "activity"} />
      <ThreadContextDragGhost />
      {target === "composer" && <div style={{ position: "fixed", left: 320, top: 200, width: 150 }}>
        <V1ThreadComposer variant="thread" runtimeMode="full-access" onRuntimeModeChange={noop}
          dropTargetKey="thread:active" onDropThreadContext={drops}
          picker={<span>Model</span>} send={<button>Send</button>} input={<textarea />} />
      </div>}
    </>));
    const find = (selector: string) => host.querySelector<HTMLElement>(selector);
    const row = (id: string) => find('[data-sidebar-row$=":' + id + '"]')!;
    const zone = () => find("[data-thread-unparent-dropzone]");
    const moves = () => command.mock.calls.filter(([cmd]) => cmd.type === "set_thread_parent");
    function pointer(type: string, element: Element, dx = 0, dy = 0) {
      const rect = element.getBoundingClientRect();
      const clientX = rect.left + rect.width / 2 + dx;
      const clientY = rect.top + rect.height / 2 + dy;
      const hit = document.elementFromPoint(clientX, clientY)!;
      hit.dispatchEvent(new PointerEvent(type, {
        clientX, clientY, pointerId: 7, button: 0, buttons: type === "pointerup" ? 0 : 1,
        pointerType: "mouse", isPrimary: true, bubbles: true, cancelable: true,
      }));
    }
    const capture = async (state: string) => {
      await new Promise(requestAnimationFrame);
      await Promise.all(host.getAnimations({ subtree: true })
        .filter((animation) => animation.effect?.getComputedTiming().endTime !== Infinity)
        .map((animation) => animation.finished));
      for (const theme of ["light", "dark"]) {
        document.documentElement.classList.toggle("dark", theme === "dark");
        document.documentElement.style.colorScheme = theme;
        await document.fonts.ready;
        await new Promise(requestAnimationFrame);
        await page.screenshot({ path: "../../../.vitest/unparent-" + state + "-" + theme + ".png" });
      }
    };
    try {
      render();
      await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
      if (!row("child")) await userEvent.click(find('[data-launch-group$=":parent"] > button')!);
      await vi.waitFor(() => expect(row("child")?.dataset.sidebarParent).toMatch(/:parent$/));
      const source = row(target === "top" ? "other" : "child");
      expect(zone()).toBeNull();
      if (target === "shelf") {
        await userEvent.dragAndDrop(source, find('[data-testid="sidebar-settled-shelf-toggle"]')!);
        await vi.waitFor(() => expect(world.threads.child!.card.organizedParentThreadId).toBeNull());
        expect(moves()).toHaveLength(1);
        expect(zone()).toBeNull();
        return;
      }
      const start = source.getBoundingClientRect().top;
      pointer("pointerdown", source);
      pointer("pointermove", source, 15);
      const section = find('[data-testid="sidebar-priority-header"]')!;
      if (target === "section") {
        pointer("pointermove", section);
        await capture("drag");
      }
      expect(source.getBoundingClientRect().top).toBe(start);
      if (target === "top") expect(zone()).toBeNull();
      else {
        expect(zone()?.textContent).toContain("Drop to move to top level");
        expect(zone()!.getBoundingClientRect().bottom).toBeLessThanOrEqual(start);
        expect(zone()!.scrollWidth).toBeLessThanOrEqual(zone()!.clientWidth);
      }
      const destination = target === "zone" ? zone()!
        : target === "project" ? find("[data-project-group-toggle]")!
        : target === "space" ? find("[data-goat2-thread-list]")!
        : target === "self" ? source
        : target === "row" ? row("other")
        : target === "composer" ? find("[data-thread-context-drop]")!
        : section;
      const offset = target === "space" ? 110 : 0;
      pointer("pointermove", destination, 0, offset);
      await new Promise(requestAnimationFrame);
      const ghost = document.querySelector<HTMLElement>("[data-thread-context-drag-ghost]")!;
      if (target === "row") {
        expect(destination.dataset.threadParentOver).toBe("true");
        expect(ghost.textContent).toContain("Move under");
        expect(ghost.getBoundingClientRect().left).toBeGreaterThan(destination.getBoundingClientRect().right);
      } else if (target === "composer" || target === "top" || target === "self") {
        expect(find("[data-thread-unparent-over]")).toBeNull();
      } else {
        expect(zone()?.dataset.threadUnparentOver).toBe("true");
        expect(ghost.textContent).toContain("Move to top level");
        if (target === "section" || target === "project") {
          expect(destination.closest<HTMLElement>("[data-sidebar-unparent-target]")?.dataset.threadUnparentOver).toBe("true");
        }
      }
      if (target === "cancel") await userEvent.keyboard("{Escape}");
      if (target === "blur") window.dispatchEvent(new Event("blur"));
      if (target === "pointercancel") pointer("pointercancel", destination);
      pointer("pointerup", destination, 0, offset);
      expect(find("[data-thread-unparent-dropzone], [data-thread-unparent-over], [data-thread-parent-over]")).toBeNull();
      if (target === "composer") {
        await vi.waitFor(() => expect(drops).toHaveBeenCalledExactlyOnceWith([expect.objectContaining({ threadId: "child" })]));
      } else expect(drops).not.toHaveBeenCalled();
      if (["top", "cancel", "blur", "pointercancel", "self", "composer"].includes(target)) {
        expect(moves()).toHaveLength(0);
        return;
      }
      const parentThreadId = target === "row" ? "other" : null;
      expect(moves().map(([cmd]) => cmd)).toEqual([{ type: "set_thread_parent", threadId: "child", parentThreadId }]);
      await vi.waitFor(() => expect(world.threads.child!.card.organizedParentThreadId).toBe(parentThreadId));
      if (parentThreadId === null) {
        render();
        await vi.waitFor(() => expect(row("child")?.hasAttribute("data-sidebar-parent")).toBe(false));
        if (target === "section") await capture("dropped");
      }
    } finally {
      window.dispatchEvent(new Event("blur"));
      root.unmount();
      host.remove();
      client.close();
      restore[Symbol.dispose]();
      document.documentElement.classList.remove("dark");
      document.documentElement.style.colorScheme = "";
    }
  },
);
