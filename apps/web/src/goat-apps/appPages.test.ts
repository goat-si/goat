// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { APPS_PAGE, appPageId, askForAppPage, isAppPageOutdated, noteAppPageHost, noteUnsavedInput, reloadAppPage, startAppPages, unsavedInputOf, useAppPages } from "./appPages.ts";
import { finishGoatAppRender, setAppsHttpTransportForTest } from "./appsApi.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";

const id = appPageId(APPS_PAGE, "notes");
const app = {
  manifest: { id: "notes", name: "Notes", description: "", level: 1, ui: { defaultSlot: "tab", icon: "apps" }, runtime: {}, permissions: {}, mcp: { tools: [] } },
  permissions: {}, source: { commitSha: "a".repeat(40) },
};
let stop = () => {};
beforeEach(async () => {
  setAppsHttpTransportForTest({ base: "http://127.0.0.1:4567", token: "t", fetcher: (async () => Response.json({ apps: [app] })) as unknown as typeof fetch });
  await goatAppsStore.refresh();
  vi.useFakeTimers();
  stop = startAppPages(null);
  goatAppsStore.openTab("notes", false);
  askForAppPage(APPS_PAGE, "notes");
});
afterEach(() => { stop(); vi.useRealTimers(); setAppsHttpTransportForTest(null); });

const load = () => useAppPages.getState().pages[id]!.load;
/** The window is closed, and shown again before it ended. */
function goesAndComesBack() {
  window.dispatchEvent(new CustomEvent("goat2:before-close", { detail: { waits: [] } }));
  window.dispatchEvent(new Event("goat2:shown-again"));
}

it("tells a host that did not answer again that a page goes on, because it gives the page no calls until then", async () => {
  const told: boolean[] = [];
  let answer: boolean | null = null;
  noteAppPageHost(id, load(), async (finishing) => { told.push(finishing); return answer; });
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(200);
  answer = true;
  await vi.advanceTimersByTimeAsync(60_000);
  expect([told, isAppPageOutdated(id)]).toEqual([[true, false, false], false]);
  // It never answers. An agent then gets the page loaded again, and words that are not stored stay until the person is done.
  answer = null;
  noteUnsavedInput(id, load(), "yes");
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(60_000);
  expect([isAppPageOutdated(id), unsavedInputOf(id)]).toEqual([true, "yes"]);
  // A late answer about the page before says nothing of the one that was loaded since.
  let late = (_isThere: boolean) => {};
  noteAppPageHost(id, load(), (finishing) => (finishing ? Promise.resolve(true) : new Promise((done) => { late = done; })));
  goesAndComesBack();
  reloadAppPage(id);
  late(false);
  await vi.advanceTimersByTimeAsync(0);
  expect(isAppPageOutdated(id)).toBe(false);
});

it("tells apart a host that does not know the call, one that has no such page, and one that did not answer", async () => {
  const asks = (fetcher: () => Promise<Response>) => finishGoatAppRender("notes", 1, false, { base: "http://127.0.0.1:4567", token: "t", fetcher });
  expect(await asks(async () => Response.json({ code: "unknown_op" }, { status: 400 }))).toBe(true);
  expect(await asks(async () => Response.json({ isThere: false }))).toBe(false);
  expect(await asks(async () => { throw new TypeError("Failed to fetch"); })).toBeNull();
  expect(await asks(async () => new Response("", { status: 503 }))).toBeNull();
});
