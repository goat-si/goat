import { expect, it } from "vitest";
import { createTestForgePort } from "./forgeUi.fixtures";
import { peopleStore } from "./prPeopleStore";

it("retains uncertain and in-flight scopes when candidate caches are trimmed", () => {
  const store = peopleStore(createTestForgePort({ enabled: true }));
  store.update("uncertain", (state) => ({ ...state, uncertain: true, message: "Check the PR", overlays: { bug: true } }));
  store.update("pending", (state) => ({ ...state, running: true, queue: [{ name: "bug", applied: true, id: "attempt" }] }));
  const read = store.nextRead("loading", "reviewerRead");
  store.update("loading", (state) => ({ ...state, reviewerLoading: true }));
  for (let index = 0; index < 140; index++) store.get(`scope-${index}`);
  expect(store.get("uncertain")).toMatchObject({ uncertain: true, message: "Check the PR", overlays: { bug: true } });
  expect(store.get("pending").queue).toHaveLength(1);
  expect(store.isCurrentRead("loading", "reviewerRead", read)).toBe(true);
});
