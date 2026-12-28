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

// #7555: "Show N more" is a choice for this window while the section stays open. It is never saved.
it("lists all of one section until that section folds, without saving it", () => {
  const stored = JSON.stringify({ sections: [
    { id: "a", title: "A", collapsed: false, members: ["one"] }, { id: "b", title: "B", collapsed: false, members: ["two"] },
  ], hideInProjects: false });
  localStorage.setItem(key, stored);
  const showsAll = () => readTopSections().sections.map(section => section.showAll);
  expect(showsAll()).toEqual([false, false]);
  changeTopSections({ type: "showAll", id: "a" });
  expect(showsAll()).toEqual([true, false]);
  expect(localStorage.getItem(key)).toBe(stored);

  // Another window renames a section: this window keeps what it lists.
  localStorage.setItem(key, stored.replace('"title":"B"', '"title":"Beta"'));
  expect(showsAll()).toEqual([true, false]);
  changeTopSections({ type: "showAll", id: "a" });
  expect(showsAll()).toEqual([false, false]);

  // Every way to fold a section puts it back on its short list; expanding all leaves an open one alone.
  changeTopSections({ type: "showAll", id: "a" });
  changeTopSections({ type: "collapse", id: "b" });
  changeTopSections({ type: "collapseAll", collapsed: false });
  expect(showsAll()).toEqual([true, false]);
  changeTopSections({ type: "collapse", id: "a" });
  changeTopSections({ type: "collapse", id: "a" });
  expect(showsAll()).toEqual([false, false]);
  changeTopSections({ type: "showAll", id: "a" });
  changeTopSections({ type: "collapseAll", collapsed: true });
  changeTopSections({ type: "collapseAll", collapsed: false });
  expect(showsAll()).toEqual([false, false]);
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

// #7001: Collapse all / Expand all write every section's fold at once and leave everything else as the person set it.
it("folds and opens every section in one write and keeps order, members and view options", () => {
  const stored = { hideInProjects: true, sections: [
    { id: "a", title: "A", members: ["one"], collapsed: true }, { id: "b", title: "B", members: ["two"], collapsed: false },
    { id: "c", title: "C", members: [], collapsed: false },
  ], compact: true };
  localStorage.setItem(key, JSON.stringify(stored));
  const saved = () => JSON.parse(localStorage.getItem(key)!);
  const folded = (collapsed: boolean) => ({ ...stored, sections: stored.sections.map(section => ({ ...section, collapsed })) });
  const changed = vi.fn();
  const stop = subscribeTopSections(changed);
  try {
    changeTopSections({ type: "collapseAll", collapsed: true });
    expect(saved()).toEqual(folded(true));
    expect(changed).toHaveBeenCalledTimes(1);
    changeTopSections({ type: "collapseAll", collapsed: true });
    expect(changed, "no fold changed, so nothing is written or announced").toHaveBeenCalledTimes(1);
    changeTopSections({ type: "collapse", id: "b" });
    expect(readTopSections().sections.map(section => section.collapsed)).toEqual([true, false, true]);
    changeTopSections({ type: "collapseAll", collapsed: false });
    expect(saved()).toEqual(folded(false));
  } finally {
    stop();
  }
});
