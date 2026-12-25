// @vitest-environment jsdom
import { beforeEach, expect, test } from "vitest";
import { bindUiHistory } from "../ui-state/history.ts";
import { buildReturnContext, buildReturnPatch, UiStore } from "../ui-state/uiState.ts";

beforeEach(() => window.history.replaceState(null, ""));
const store = () => new UiStore({ mode: "threads", threadId: "t1" }, null);

test("an open job has no open thread, and naming a thread leaves the job", () => {
  const ui = store();
  ui.set({ externalJobId: "j1", threadId: null });
  expect(ui.get()).toMatchObject({ externalJobId: "j1", threadId: null });
  ui.set({ mode: "threads" });
  expect(ui.get().externalJobId).toBe("j1");
  ui.set({ threadId: "t2" });
  expect(ui.get().externalJobId).toBeNull();
  ui.set({ externalJobId: "j1", threadId: null });
  ui.set({ threadId: null });
  expect(ui.get().externalJobId).toBeNull();
});

test("back and forward return to the job", async () => {
  const ui = store();
  const stop = bindUiHistory(ui);
  ui.set({ externalJobId: "j1", threadId: null });
  const place = window.history.state as unknown;
  ui.set({ threadId: "t2" });
  window.dispatchEvent(new PopStateEvent("popstate", { state: place }));
  expect(ui.get()).toMatchObject({ externalJobId: "j1", threadId: null });
  stop();
});

test("Settings returns to the job it was opened from", () => {
  const ui = store();
  ui.set({ externalJobId: "j1", threadId: null });
  ui.set({ mode: "settings" });
  ui.set(buildReturnPatch(ui.get().returnContext));
  expect(ui.get()).toMatchObject({ mode: "threads", externalJobId: "j1", threadId: null, returnContext: null });
  expect(buildReturnContext(store().get())).toEqual({ mode: "threads", threadId: "t1" });
});
