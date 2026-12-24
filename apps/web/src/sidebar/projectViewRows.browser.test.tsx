// Group By Project draws the same rows as the usual list: the same inset around the open row, the same title size in a
// section, and the same ink for what waits on the person. Blue is unread alone.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type { ThreadCard } from "@goat2/contracts-rs";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { V1I18n } from "../i18n.tsx";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";
import { changeTopSections } from "./topSections.ts";

const noop = () => {};
const AT = "2026-12-14T05:00:00Z";
let cleanup = () => {};
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const card = (id: string, extra: Partial<ThreadCard>): ThreadCard =>
  ({ ...blankCard(id, "user", "Review the release notes of every region", AT, { botId: null, parent: null, model: "gpt-6", cwd: "/work/Atlas" }), ...extra });

async function mount(view: "projects" | "activity") {
  await page.viewport(768, 700);
  const host = document.createElement("aside");
  host.setAttribute("data-v1", "");
  host.style.cssText = "width:236px;height:100vh;display:flex;flex-direction:column;background:var(--surface-sidebar)";
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, projectsSidebarEnabled: view === "projects" });
  cleanup = () => {
    root.unmount();
    client.close();
    restore[Symbol.dispose]();
    host.remove();
  };
  const cards = {
    open: card("open", { pinnedAt: AT }),
    ask: card("ask", { status: "needs_you", openAsks: 1, needsYou: { kind: "question" } as unknown as ThreadCard["needsYou"] }),
    plain: card("plain", {}),
  };
  flushSync(() => root.render(
    <HostProvider value={{ client, now: () => new Date(AT), desktop: false, build: null }}>
      <V1I18n>
        <ThreadSidebarList
          cards={cards} activeThreadId="open" providers={null} projects={[]} sidebarView={view}
          foldOpen={false} onFoldOpenChange={noop} snoozedOpen={false} onSnoozedOpenChange={noop}
          onOpenThread={noop} onPin={noop} onUnpin={noop} onReorderPinned={async () => true}
          onRename={noop} onSettle={noop} onUnsettle={noop} onSnooze={noop} onUnsnooze={noop}
          onSetAutoSettle={noop} onArchive={noop} onRegenerateTitle={noop} onDelete={noop}
          onError={noop} onMarkUnread={noop} onMarkThreadsRead={async (ids) => new Set(ids)}
        />
      </V1I18n>
    </HostProvider>,
  ));
  return host;
}

const inset = (host: HTMLElement) => {
  const row = host.querySelector<HTMLElement>('[data-sidebar-row][aria-current="page"], [data-sidebar-row][data-row-selected="true"]')!.getBoundingClientRect();
  const list = host.querySelector<HTMLElement>("[data-goat2-thread-list]")!.getBoundingClientRect();
  return [row.left - list.left, list.right - row.right];
};

it("keeps the open pinned row off the edges as the usual list does", async () => {
  const usual = inset(await mount("activity"));
  cleanup();
  const byProject = inset(await mount("projects"));
  expect(usual[0]).toBeGreaterThan(0);
  expect(byProject).toEqual(usual);
});

it("draws a section row with the title size and the question ink of the usual row", async () => {
  changeTopSections({ type: "create", title: "This week", member: "ask" });
  const host = await mount("projects");
  const member = await vi.waitFor(() => {
    const row = host.querySelector<HTMLElement>("[data-top-member]");
    expect(row).not.toBeNull();
    return row!;
  });
  const usual = host.querySelector<HTMLElement>("[data-sidebar-row] span[dir]")!;
  const title = member.querySelector<HTMLElement>("span[dir]")!;
  expect(getComputedStyle(title).fontSize).toBe("13px");
  expect(getComputedStyle(title).fontSize).toBe(getComputedStyle(usual).fontSize);
  expect(getComputedStyle(title).lineHeight).toBe(getComputedStyle(usual).lineHeight);
  const mark = member.querySelector<HTMLElement>('[data-top-status="input"]')!;
  const probe = document.createElement("span");
  probe.style.color = "var(--fg-primary)";
  host.append(probe);
  expect(getComputedStyle(mark).color).toBe(getComputedStyle(probe).color);
});
