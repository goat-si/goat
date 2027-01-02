// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { APPS_PAGE, appPageId, askForAppPage, isAppPageOutdated, noteAppPageHost, noteAppPageSettles, noteUnsavedInput, reloadAppPage, startAppPages, storesBeforeChange, unsavedInputOfApp, useAppPages } from "./appPages.ts";
import { finishGoatAppRender, setAppsHttpTransportForTest } from "./appsApi.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { updateApp } from "./updateApp.ts";

const id = appPageId(APPS_PAGE, "notes");
const app = {
  manifest: { id: "notes", name: "Notes", description: "", level: 1, ui: { defaultSlot: "tab", icon: "apps" }, runtime: {}, permissions: {}, mcp: { tools: [] } },
  permissions: {}, revision: 1, source: { commitSha: "a".repeat(40) },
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
afterEach(() => { stop(); vi.useRealTimers(); vi.restoreAllMocks(); setAppsHttpTransportForTest(null); });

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
  // One that was started again has no such page until the page renewed its session. That does not end the page, and somebody
  // who asks for it does not wait for the next try.
  answer = false;
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(5_000);
  expect(heard()).toEqual([true, false, false, false, false]);
  askForAppPage(APPS_PAGE, "notes");
  expect(heard()).toEqual([false]);
  // Nothing more is said for the page before once another one was loaded.
  await vi.advanceTimersByTimeAsync(0);
  reloadAppPage(id);
  await vi.advanceTimersByTimeAsync(60_000);
  expect([heard(), isAppPageOutdated(id)]).toEqual([[], false]);
});

it("tells apart a host that does not know the call, one that has no such page, and one that did not answer", async () => {
  const asks = (fetcher: () => Promise<Response>) => finishGoatAppRender("notes", 1, false, { base: "http://127.0.0.1:4567", token: "t", fetcher });
  expect(await asks(async () => Response.json({ code: "unknown_op" }, { status: 400 }))).toBe(true);
  expect(await asks(async () => Response.json({ isThere: false }))).toBe(false);
  expect(await asks(async () => { throw new TypeError("Failed to fetch"); })).toBeNull();
  expect(await asks(async () => new Response("", { status: 503 }))).toBeNull();
});

it("lets the pages of an app store what was done in them last before its version changes, and frees them when the host never answers", async () => {
  const told: boolean[] = [], change = vi.fn((_isAllStored: boolean) => goatAppsStore.updateSha("notes", "b".repeat(40), true));
  let answer: boolean | null = null;
  const isChanging = () => (useAppPages.getState().changing.notes ?? 0) > 0;
  noteAppPageHost(id, load(), async (finishing) => { told.push(finishing); return answer; });
  const hangs = (_url: unknown, init?: RequestInit) => new Promise<Response>((_, fails) => init?.signal?.addEventListener("abort", () => fails(init.signal!.reason)));
  setAppsHttpTransportForTest({ base: "http://127.0.0.1:4567", token: "t", fetcher: hangs as typeof fetch });
  // It has not heard yet that the page goes on when the update starts and an agent asks for the page.
  goesAndComesBack();
  await vi.advanceTimersByTimeAsync(100);
  noteUnsavedInput(id, load(), "maybe");
  expect([unsavedInputOfApp("notes"), unsavedInputOfApp("other")]).toEqual(["maybe", null]);
  noteAppPageSettles(id, load(), Date.now() + 3_000, "open");
  const before = load(), failed = storesBeforeChange("notes", change);
  askForAppPage(APPS_PAGE, "notes");
  await vi.advanceTimersByTimeAsync(200);
  answer = true;
  await vi.advanceTimersByTimeAsync(2_700);
  expect([change.mock.calls, told, isChanging()]).toEqual([[], [true, false, true, true], true]);
  await vi.advanceTimersByTimeAsync(300_200);
  expect([await failed, change.mock.calls, told, isChanging()]).toEqual([expect.objectContaining({ code: "no_answer" }), [[true]], [true, false, true, true, false], false]);
  // The host finished it after all. The page stays as it is, with what somebody typed in it since.
  goatAppsStore.show({ ...goatAppsStore.getSnapshot().installed[0]!, revision: 2, source: { commitSha: "b".repeat(40) } } as never);
  await vi.advanceTimersByTimeAsync(1_000);
  expect([load(), unsavedInputOfApp("notes")]).toEqual([before, "maybe"]);
  // A write without an end holds it for 4 seconds. Two changes at once end one by one.
  noteAppPageSettles(id, load(), Infinity, "open");
  const slow = vi.fn(async (isAllStored: boolean) => isAllStored), ends = Promise.withResolvers<void>();
  const other = storesBeforeChange("notes", () => ends.promise), done = storesBeforeChange("notes", slow);
  await vi.advanceTimersByTimeAsync(3_900);
  expect(slow).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(200);
  expect([await done, isChanging()]).toEqual([false, true]);
  ends.reject(new Error("offline"));
  await expect(other).rejects.toThrow("offline");
  expect(isChanging()).toBe(false);
});

it("asks before an update, and once more for a change that was not stored, also of somebody who agreed to lose other words", async () => {
  const asks = vi.spyOn(window, "confirm").mockReturnValue(false).mockReturnValueOnce(true);
  for (const [unsaved, lastChange] of [["yes", "refused"], ["no", "stored"]] as const) {
    noteUnsavedInput(id, load(), unsaved);
    noteAppPageSettles(id, load(), 0, lastChange);
    const done = updateApp(goatAppsStore.getSnapshot().installed[0]!, "b".repeat(40));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(await done).toBeNull();
  }
  expect(asks.mock.calls.flat()).toEqual(["text that is not saved yet", "could not save its last change", "has to load again"].map((words) => expect.stringContaining(words)));
});
