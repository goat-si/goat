// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { APPS_PAGE, appPageId, askForAppPage, isAppPageOutdated, noteAppPageHost, reloadAppPage, startAppPages, useAppPages } from "./appPages.ts";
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
  const heard = () => told.splice(0);
  noteAppPageHost(id, load(), async (finishing) => { told.push(finishing); return answer; });
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(200);
  // It goes once more, and this time the host hears it. What was under way from before says nothing any more.
  answer = true;
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(0);
  answer = null;
  await vi.advanceTimersByTimeAsync(60_000);
  askForAppPage(APPS_PAGE, "notes");
  expect(heard()).toEqual([true, false, true, false]);
  // It never answers. An agent that asks for the page shows that it is there again, and then it hears it.
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(60_000);
  answer = true;
  askForAppPage(APPS_PAGE, "notes");
  await vi.advanceTimersByTimeAsync(60_000);
  expect([heard(), isAppPageOutdated(id)]).toEqual([[true, false, false, false, false, false, false], false]);
  // One that was started again has no such page until the page renewed its session, so only its last word counts.
  answer = false;
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(5_000);
  expect(isAppPageOutdated(id)).toBe(false);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(isAppPageOutdated(id)).toBe(true);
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
