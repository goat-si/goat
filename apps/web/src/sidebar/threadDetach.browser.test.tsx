// #7242: the row menu's Move submenu detaches a launched thread from its launcher in the real sidebar.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type { ThreadCard } from "@goat2/contracts-rs";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { dismissContextMenu } from "../contextMenuFallback.ts";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { V1I18n } from "../i18n.tsx";
import { resetLaunchGroupSession } from "../components/sidebar/useLaunchGroups.ts";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";

const noop = () => {};
const now = Date.parse("2026-12-24T05:00:00Z");

it("detaches a launched thread from the row menu", async () => {
  await page.viewport(720, 520);
  localStorage.removeItem("goat:sidebar:launch-groups-expanded");
  resetLaunchGroupSession();
  const host = document.createElement("aside");
  // As the app does: the menu mounts on the body, and the styles are scoped to data-v1.
  document.body.setAttribute("data-v1", "");
  host.style.cssText = "width:300px;height:100vh;padding:6px 4px;display:flex;flex-direction:column;background:var(--surface-sidebar)";
  document.body.append(host);
  const root = createRoot(host);
  const world = demoWorld();
  for (const id of Object.keys(world.threads)) delete world.threads[id];
  for (const [index, [id, title]] of ([["old", "Coordinate the July release"], ["lane", "Fix the sign-in race"], ["notes", "Write release notes"]] as const).entries()) {
    const card: ThreadCard = {
      ...blankCard(id, "user", title, new Date(now - index * 60000).toISOString(), { botId: null, parent: null, model: "gpt-6", cwd: "/work/Atlas" }),
      status: "running", activeRunId: "run-" + id,
      ...(id === "lane" ? { launchedBy: { kind: "launch", threadId: "old", environmentId: null, environmentLabel: null, threadTitle: "Coordinate the July release", via: "thread_launch" } } : {}),
    };
    world.threads[id] = { card, lines: [] };
  }
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const restore = __setClientSettingsForTests(DEFAULT_CLIENT_SETTINGS);
  const cards = () => Object.fromEntries(Object.entries(world.threads).map(([id, thread]) => [id, thread.card]));
  const render = () => flushSync(() => root.render(
    <HostProvider value={{ client, now: () => new Date(now), desktop: false, build: null }}>
      <V1I18n>
        <ThreadSidebarList cards={cards()} activeThreadId="lane" providers={null} projects={[]} sidebarView="activity"
          foldOpen={false} onFoldOpenChange={noop} snoozedOpen={false} onSnoozedOpenChange={noop}
          onOpenThread={noop} onPin={noop} onUnpin={noop} onReorderPinned={async () => true} onRename={noop} onSettle={noop}
          onUnsettle={noop} onSnooze={noop} onUnsnooze={noop} onSetAutoSettle={noop} onArchive={noop} onRegenerateTitle={noop}
          onDelete={noop} onError={noop} onMarkThreadsRead={async () => new Set<string>()} />
      </V1I18n>
    </HostProvider>));
  const row = () => host.querySelector<HTMLElement>('[data-sidebar-row$=":lane"]');
  const item = (label: string) => vi.waitFor(() => {
    const found = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => el.textContent?.trim() === label);
    expect(found).toBeDefined();
    return found!;
  });
  const capture = async (state: string) => {
    for (const theme of ["light", "dark"]) {
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      await document.fonts.ready;
      await new Promise(requestAnimationFrame);
      // Rows fade in and move; the running spinners never end.
      const ending = document.getAnimations().filter((a) => Number.isFinite(a.effect?.getComputedTiming().endTime));
      await Promise.allSettled(ending.map((a) => a.finished));
      await page.screenshot({ path: "../../../.vitest/detach-" + state + "-" + theme + ".png" });
    }
  };
  try {
    render();
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    if (!row()) await userEvent.click(host.querySelector('[data-launch-group$=":old"] > button')!);
    await vi.waitFor(() => expect(row()?.dataset.sidebarParent).toMatch(/:old$/));
    const at = row()!.getBoundingClientRect();
    row()!.dispatchEvent(new MouseEvent("contextmenu", { clientX: at.left + 150, clientY: at.top + 12, bubbles: true }));
    await userEvent.hover(await item("Move"));
    const detach = await item("Detach from parent thread");
    expect(detach.querySelector("svg")).not.toBeNull();
    await capture("menu");
    await userEvent.click(detach);
    await vi.waitFor(() => expect(world.threads.lane!.card.launchedBy).toBeUndefined());
    render();
    await vi.waitFor(() => expect(row()?.hasAttribute("data-sidebar-parent")).toBe(false));
    await capture("done");
  } finally {
    dismissContextMenu();
    root.unmount();
    client.close();
    host.remove();
    document.body.removeAttribute("data-v1");
    restore[Symbol.dispose]();
    document.documentElement.classList.remove("dark");
    document.documentElement.style.colorScheme = "";
  }
});
