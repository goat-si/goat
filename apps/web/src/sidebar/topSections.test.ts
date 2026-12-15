// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { threadKey } from "../host/threadIdentity.ts";
import { changeTopSections, readTopSections, subscribeTopSections } from "./topSections.ts";

const key = "goat2:sidebar:top-sections:v1";
afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
  readTopSections();
});

it("moves only the targeted machine's reference and ignores stale destinations", () => {
  const remote = threadKey("same", { nodeId: "peer" });
  changeTopSections({ type: "create", title: " Alpha ", member: "same" });
  const first = readTopSections().sections[0]!.id;
  changeTopSections({ type: "add", id: first, member: remote });
  changeTopSections({ type: "create", title: "Beta", member: remote });
  const second = readTopSections().sections[1]!.id;
  changeTopSections({ type: "add", id: "gone", member: remote });
  changeTopSections({ type: "remove", id: first, member: remote });
  changeTopSections({ type: "rename", id: second, title: "  " });
  expect(readTopSections().sections.map(s => [s.title, s.members])).toEqual([["Alpha", ["same"]], ["Beta", [remote]]]);
  changeTopSections({ type: "move", id: first, delta: 1 });
  changeTopSections({ type: "collapse", id: second });
  expect(JSON.parse(localStorage.getItem(key)!)).toEqual({
    hideInProjects: false, sections: [
      { id: second, title: "Beta", members: [remote], collapsed: true },
      { id: first, title: "Alpha", members: ["same"], collapsed: false },
    ],
  });
});

it("reads cross-window changes and rejects malformed or duplicate references", () => {
  const changed = vi.fn();
  const stop = subscribeTopSections(changed);
  try {
    localStorage.setItem(key, "invalid");
    expect(readTopSections().sections).toEqual([]);
    localStorage.setItem(key, JSON.stringify({ sections: [
      null, { id: "a", title: "A", members: ["one", 1, "one"] }, { id: "a", title: "B", members: [] },
      { id: "c", title: "C", members: ["one", "two"] },
    ] }));
    window.dispatchEvent(new StorageEvent("storage", { key }));
    expect(changed).toHaveBeenCalledOnce();
    expect(readTopSections().sections.map(s => s.members)).toEqual([["one"], ["two"]]);
  } finally {
    stop();
  }
});

it("keeps edits usable when the browser refuses writes", () => {
  changeTopSections({ type: "create", title: "Review", member: "a" });
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("quota"); });
  changeTopSections({ type: "visibility" });
  expect(readTopSections().hideInProjects).toBe(true);
  const id = readTopSections().sections[0]!.id;
  changeTopSections({ type: "delete", id });
  expect(readTopSections().sections).toEqual([]);
});
