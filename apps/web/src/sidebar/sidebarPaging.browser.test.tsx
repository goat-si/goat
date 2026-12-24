import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type { ClientFrame, HostFrame, Project, ThreadCard } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { V1I18n } from "../i18n.tsx";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";
import { ThreadSidebarHeader } from "./ThreadSidebarHeader.tsx";

const noop = () => {};
const now = Date.parse("2026-12-14T05:00:00Z");
const recent = [
  "Restore the last workspace", "Review search filters", "Sync desktop preferences", "Retry interrupted imports",
  "Sort releases by date", "Trace a slow build", "Fix keyboard navigation", "Check the offline cache",
  "Update the onboarding guide", "Polish dark mode",
];
function fixture(folder: string, count: number) {
  return Object.fromEntries(Array.from({ length: count }, (_, i) => {
    const id = folder + "-" + i;
    const card = blankCard(id, "user", "Review pull request #" + (4210 - i), new Date(now - i * 60000).toISOString(), {
      botId: null, parent: null, model: "gpt-6", cwd: "/work/" + folder,
    });
    return [id, card];
  }));
}

function ProjectList({ client, items, activeThreadId, projects = [] }: {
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
            cards={items} activeThreadId={activeThreadId} providers={null} projects={projects} sidebarView="projects"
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

it("pages a thousand project threads independently and retains the selected and urgent rows", async () => {
  await page.viewport(768, 900);
  const host = document.createElement("aside");
  host.setAttribute("data-v1", "");
  host.style.cssText = "width:236px;height:100vh;overflow:auto;background:var(--surface-sidebar)";
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarThreadPreviewCount: 10 });
  const cards = fixture("Atlas", 1000);
  function render(activeThreadId: string | null = null, items = cards) {
    flushSync(() => root.render(
      <ProjectList client={client} items={items} activeThreadId={activeThreadId} />,
    ));
  }
  const bucket = (folder = "Atlas") => host.querySelector<HTMLElement>('[data-project-group$="' + folder + '"]')!;
  const rows = (folder?: string) => bucket(folder).querySelectorAll("[data-sidebar-row]").length;
  function click(control: string, folder?: string) {
    const button = bucket(folder).querySelector<HTMLButtonElement>("[data-project-" + control + "]");
    expect(button).toBeTruthy();
    flushSync(() => button!.click());
  }
  async function capture(state: string) {
    for (const theme of ["light", "dark"]) {
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      await page.screenshot({ element: host, path: "../../../.vitest/web-" + state + theme + ".png" });
    }
  }
  try {
    const start = performance.now();
    render();
    const initial = rows();
    const mounted = performance.now();
    click("show-more");
    const first = rows();
    console.info("sidebarPaging", JSON.stringify({ initial, first, mountMs: mounted - start, clickMs: performance.now() - mounted }));
    expect(initial).toBe(10);
    expect(first).toBe(30);
    bucket().querySelector<HTMLElement>("[data-project-show-less]")!.scrollIntoView({ block: "end" });
    await capture("expanded-");
    click("show-more");
    expect(rows()).toBe(50);
    click("show-less");
    expect(rows()).toBe(10);
    // Keep the timed 1,000-card fixture identical across revisions. Give the first
    // page varied title lengths for the separate narrow-width and theme screenshots.
    const preview = { ...cards };
    for (const [index, title] of recent.entries()) {
      const key = "Atlas-" + index;
      preview[key] = { ...cards[key]!, title };
    }
    render(null, preview);
    host.scrollTop = 0;
    expect(bucket().querySelector("[data-project-show-more]")?.textContent).toContain("990 left");
    await capture("");
    host.style.width = "168px";
    const control = bucket().querySelector<HTMLElement>("[data-project-show-more]")!;
    expect(control.scrollWidth).toBeLessThanOrEqual(control.clientWidth);
    host.style.width = "236px";
    click("show-more");
    click("group-toggle");
    expect(rows()).toBe(0);
    click("group-toggle");
    expect(rows()).toBe(10);
    const more = { ...cards, ...fixture("Beacon", 80), "Atlas-998": { ...cards["Atlas-998"]!, status: "running" as const } };
    render("Atlas-999", more);
    expect(rows()).toBe(12);
    click("show-more", "Beacon");
    expect(rows("Beacon")).toBe(30);
    expect(rows()).toBe(12);
    click("group-toggle");
    expect(rows()).toBe(2);
    expect(bucket().textContent).toContain("#3211");
    expect(bucket().textContent).toContain("#3212");
  } finally {
    document.documentElement.classList.remove("dark");
    document.documentElement.style.removeProperty("color-scheme");
    root.unmount();
    client.close();
    restore[Symbol.dispose]();
    host.remove();
  }
});

it.each(["selection", "saved section"])("requests one terminal window per click with an off-page %s", async (source) => {
  const sent: ClientFrame[] = [];
  let receive: (frame: HostFrame) => void = noop;
  const client = new HostClient({
    state: "open", send: frame => sent.push(frame), close: noop,
    onFrame: callback => { receive = callback; return noop; }, onState: () => noop,
  }, { outbox: memoryStorage(), cache: null, demo: null });
  const timestamp = new Date(now).toISOString();
  const projects = [{ id: "atlas", title: "Atlas", workspaceRoot: "/work/Atlas", createdAt: timestamp,
    updatedAt: timestamp, deletedAt: null, scripts: [], defaultModelSelection: null }];
  const cards = Object.values(fixture("Atlas", 1000)).map(c => ({ ...c, projectId: "atlas" }));
  const reads = () => sent.filter(frame => frame.type === "subscribe_cards");
  function respond(subId: string, from: number, to: number) {
    for (const card of cards.slice(from, to)) receive({ type: "card_changed", subId, card });
    receive({ type: "card_page", subId, pages: [{ projectId: "atlas", before: String(to), totalCount: 1000, remaining: 1000 - to }] });
  }
  const host = document.createElement("aside");
  document.body.append(host);
  const root = createRoot(host);
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarThreadPreviewCount: 10 });
  function Live() {
    const { state } = useSyncExternalStore(client.subscribe, client.getSnapshot);
    return <ProjectList client={client} items={state.cards} activeThreadId={source === "selection" ? "Atlas-999" : null} projects={projects} />;
  }
  try {
    if (source === "saved section") {
      localStorage.setItem("goat2:sidebar:top-sections:v1", JSON.stringify({
        sections: [{ id: "s", title: "Saved", collapsed: false, members: ["Atlas-999"] }], hideInProjects: false,
      }));
    }
    const first = reads()[0]!;
    expect(first.projectPage?.kind).toBe("initial");
    const start = performance.now();
    respond(first.subId, 0, 10);
    receive({ type: "cards_caught_up", subId: first.subId, cursor: { epoch: "demo", cardSeq: 1000 } });
    flushSync(() => root.render(<Live />));
    const rows = () => host.querySelectorAll("[data-project-group] [data-sidebar-row]").length;
    const mountMs = performance.now() - start;
    expect(rows()).toBe(10);
    if (source === "selection") expect(reads()).toHaveLength(1);
    const lookup = source === "selection" ? client.lookupProjectCards(["Atlas-999"]) : null;
    await expect.poll(() => reads().length).toBe(2);
    const request = reads()[1]!;
    expect(request.projectPage).toMatchObject({ kind: "lookup", threadIds: ["Atlas-999"] });
    receive({ type: "card_changed", subId: request.subId, card: cards[999]! });
    receive({ type: "card_page", subId: request.subId, pages: [] });
    if (lookup) expect(await lookup).toBe(true);
    else {
      await expect.poll(() => host.querySelector("[data-top-member]")?.textContent).toContain("#3211");
      expect(rows()).toBe(10);
      expect(reads()).toHaveLength(2);
      return;
    }
    await expect.element(page.getByText("Review pull request #3211")).toBeVisible();
    expect(rows()).toBe(11);
    const button = () => host.querySelector<HTMLButtonElement>("[data-project-show-more]")!;
    for (const offset of [10, 30]) {
      const count = reads().length;
      flushSync(() => button().click());
      expect(reads()).toHaveLength(count + 1);
      const read = reads().at(-1)!;
      expect(read.projectPage).toMatchObject({ kind: "next", before: String(offset), projectId: "atlas" });
      expect(button().disabled).toBe(true);
      respond(read.subId, offset, offset + 20);
      await expect.element(page.getByText("Review pull request #" + (4211 - offset - 20))).toBeVisible();
      expect(rows()).toBe(offset + 21);
    }
    flushSync(() => host.querySelector<HTMLButtonElement>("[data-project-show-less]")!.click());
    expect(rows()).toBe(11);
    expect(reads()).toHaveLength(4);
    console.info("bounded host bootstrap", JSON.stringify({ mountMs, initial: 10, selected: 1, requestCount: reads().length }));
  } finally {
    localStorage.removeItem("goat2:sidebar:top-sections:v1");
    root.unmount();
    client.close();
    restore[Symbol.dispose]();
    host.remove();
  }
});
