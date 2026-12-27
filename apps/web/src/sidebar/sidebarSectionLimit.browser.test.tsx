// #7555: Threads per section is picked in the organize popover and holds for every open top section of the sidebar.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type { ThreadCard } from "@goat2/contracts-rs";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { __setClientSettingsForTests, getClientSettings } from "../hooks/useSettings.ts";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";
import { readTopSections } from "./topSections.ts";

const noop = () => {};
let cleanup = () => {};
afterEach(() => {
  cleanup();
  setWebLocaleForTest(null);
  localStorage.clear();
  readTopSections();
});

async function mount() {
  await page.viewport(900, 900);
  const cards: Record<string, ThreadCard> = {};
  const ids = { rel: Array.from({ length: 9 }, (_, i) => "rel-" + (i + 1)), ops: ["ops-1", "ops-2"] };
  for (const [index, id] of [...ids.rel, ...ids.ops].entries()) {
    const at = "2026-12-14T05:" + String(40 - index).padStart(2, "0") + ":00Z";
    cards[id] = blankCard(id, "user", "Thread " + id, at, { botId: null, parent: null, model: "gpt-6", cwd: "/work/Atlas" });
  }
  localStorage.setItem("goat2:sidebar:top-sections:v1", JSON.stringify({ hideInProjects: true, sections: [
    { id: "rel", title: "Release", collapsed: false, members: ids.rel.toReversed() },
    { id: "ops", title: "Ops", collapsed: false, members: ids.ops },
  ] }));
  const host = document.createElement("aside");
  host.setAttribute("data-v1", "");
  host.style.cssText = "width:280px;height:100vh;display:flex;flex-direction:column;background:var(--surface-sidebar)";
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, projectsSidebarEnabled: true });
  cleanup = () => {
    root.unmount();
    client.close();
    restore[Symbol.dispose]();
    host.remove();
  };
  flushSync(() => root.render(
    <HostProvider value={{ client, now: () => new Date("2026-12-14T06:00:00Z"), desktop: false, build: null }}>
      <V1I18n>
        <ThreadSidebarList
          cards={cards} activeThreadId={null} providers={null} projects={[]} sidebarView="projects"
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

it("limits the open sections from the organize popover and shows all of them again", async () => {
  const host = await mount();
  const rows = () => [...host.querySelectorAll("[data-top-member]")].map((row) => row.getAttribute("data-top-member"));
  const releases = (count: number) => Array.from({ length: count }, (_, i) => "rel-" + (i + 1));
  await expect.poll(rows).toEqual([...releases(9), "ops-1", "ops-2"]);
  expect(host.querySelector("[data-top-show-more]")).toBeNull();

  await userEvent.click(host.querySelector("[data-sidebar-organize-trigger]")!);
  await page.getByRole("button", { name: "Advanced" }).click();
  const limit = page.getByRole("combobox", { name: "Threads per section" });
  await expect.element(limit).toHaveTextContent("Show all");
  await limit.click();
  await expect.poll(() => page.getByRole("option").elements().map((option) => option.textContent))
    .toEqual(["Show all", ...Array.from({ length: 15 }, (_, i) => String(i + 1))]);
  await page.getByRole("option", { name: "5", exact: true }).click();
  await expect.element(limit, { message: "the popover stays open" }).toHaveTextContent("5");
  expect(getClientSettings().sidebarSectionThreadPreviewCount).toBe(5);
  expect(getClientSettings().sidebarThreadPreviewCount, "projects keep their own limit").toBe(10);
  await expect.poll(rows).toEqual([...releases(5), "ops-1", "ops-2"]);

  await limit.click();
  await page.getByRole("option", { name: "Show all" }).click();
  await expect.poll(rows).toEqual([...releases(9), "ops-1", "ops-2"]);
  expect(getClientSettings().sidebarSectionThreadPreviewCount).toBeNull();
  await userEvent.keyboard("{Escape}");
  await expect.element(limit).not.toBeInTheDocument();
});

it("puts Show more on the rows' left edge and keeps it focused through Show less", async () => {
  localStorage.clear();
  const host = await mount();
  const restore = __setClientSettingsForTests({ ...getClientSettings(), sidebarSectionThreadPreviewCount: 5 });
  try {
    const more = page.getByRole("button", { name: "Show 4 more" });
    await expect.element(more).toBeVisible();
    const title = host.querySelector<HTMLElement>('[data-top-member="rel-5"]')!;
    const button = more.element() as HTMLElement;
    const left = (element: HTMLElement) => element.getBoundingClientRect().left + Number.parseFloat(getComputedStyle(element).paddingLeft);
    expect(left(button)).toBe(left(title));
    button.focus();
    await userEvent.keyboard("{Enter}");
    await expect.poll(() => host.querySelectorAll('[data-top-section="rel"] [data-top-member]').length).toBe(9);
    expect(document.activeElement?.textContent).toBe("Show less");
    await userEvent.keyboard("{Enter}");
    await expect.poll(() => host.querySelectorAll('[data-top-section="rel"] [data-top-member]').length).toBe(5);
    expect(document.activeElement?.textContent).toBe("Show 4 more");
  } finally {
    restore[Symbol.dispose]();
  }
});

it("fits the setting's label beside Show all in every language", async () => {
  const host = await mount();
  await userEvent.click(host.querySelector("[data-sidebar-organize-trigger]")!);
  await page.getByRole("button", { name: "Advanced" }).click();
  const cut: string[] = [];
  for (const locale of ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] as const) {
    await loadWebLocale(locale);
    flushSync(() => setWebLocaleForTest(locale));
    const label = webT("sidebar.organize.threadsPerSection");
    const text = page.getByText(label, { exact: true });
    await expect.element(text).toBeVisible();
    const { scrollWidth, clientWidth } = text.element();
    if (scrollWidth > clientWidth) cut.push(locale + ": " + label + " " + scrollWidth + " > " + clientWidth);
  }
  expect(cut).toEqual([]);
});
