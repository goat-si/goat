import { describe, expect, it } from "vitest";
import { createMuxLayout, focusPane, splitPane, toggleMaximizePane } from "@goat2/client";
import {
  activeSpace,
  applyAutoNames,
  autoSpaceName,
  contentOf,
  dropOnStage,
  EMPTY_SPACES,
  focusedEntity,
  MUX_MAX_SPACES,
  namePart,
  openEntity,
  paneForEntity,
  reconcileSpaces,
  renameSpace,
  spaceEntities,
  spacePanes,
  spacesVisible,
  type MuxEntity,
  type MuxSpace,
  type SpacesState,
} from "./spaces.ts";
import { createSpacesStore, parseSpaces, serializeSpaces, SPACES_STORAGE_KEY } from "./spacesStore.ts";

const chat = (threadKey: string): MuxEntity => ({ kind: "chat", threadKey });
const term = (threadKey: string, terminalId: string, machineId = "local"): MuxEntity => ({ kind: "terminal", threadKey, terminalId, machineId, cwd: "/w" });
const TITLES: Record<string, string> = { a: "Alpha refactor plan", b: "Beta", c: "Gamma", d: "Delta" };
const titleOf = (e: MuxEntity) => (e.kind === "chat" ? TITLES[e.threadKey] ?? e.threadKey : "zsh " + e.terminalId);

function createSpace(state: SpacesState, a: MuxEntity, b: MuxEntity, now = 1): SpacesState {
  const single = { ...state, activeSpaceId: null };
  const result = dropOnStage(single, { entity: b, zone: "right", singleEntity: a, maxPanes: 6, now });
  expect(result.outcome).toBe("created_space");
  return result.state;
}

function fakeTimers() {
  let now = 1000;
  const timers: { at: number; fn: () => void; id: number }[] = [];
  let next = 0;
  return {
    deps: {
      now: () => now,
      setTimer: (fn: () => void, ms: number) => { const id = ++next; timers.push({ at: now + ms, fn, id }); return id; },
      clearTimer: (id: unknown) => { const i = timers.findIndex((t) => t.id === id); if (i >= 0) timers.splice(i, 1); },
    },
    advance(ms: number) {
      now += ms;
      for (;;) {
        const due = timers.filter((t) => t.at <= now).sort((x, y) => x.at - y.at)[0];
        if (!due) break;
        timers.splice(timers.indexOf(due), 1);
        due.fn();
      }
    },
  };
}

function memoryStorage() {
  const data = new Map<string, string>();
  return { data, getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => { data.set(k, v); }, removeItem: (k: string) => { data.delete(k); } };
}

describe("Space lifecycle", () => {
  it("creates a Space from an edge drop in the single view, with the open entity and the dropped one", () => {
    const state = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    const space = activeSpace(state);
    expect(space).not.toBeNull();
    expect(spaceEntities(space as MuxSpace)).toEqual([chat("a"), chat("b")]);
    expect(focusedEntity(space as MuxSpace)).toEqual(chat("b"));
  });

  it("a center drop in the single view opens the entity without making a Space", () => {
    const result = dropOnStage(EMPTY_SPACES, { entity: chat("b"), zone: "center", singleEntity: chat("a"), maxPanes: 6, now: 1 });
    expect(result).toEqual({ state: EMPTY_SPACES, outcome: "open_single" });
  });

  it("an entity already in the Space is focused, never duplicated", () => {
    const state = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    const space = activeSpace(state) as MuxSpace;
    const paneA = paneForEntity(space, chat("a")) as string;
    const again = dropOnStage(state, { entity: chat("a"), zone: "bottom", targetPaneId: paneForEntity(space, chat("b")), maxPanes: 6, now: 2 });
    expect(again.outcome).toBe("focused_existing");
    const after = activeSpace(again.state) as MuxSpace;
    expect(spacePanes(after)).toHaveLength(2);
    expect(after.layoutTree.focusedPaneId).toBe(paneA);
    const terminal = dropOnStage(again.state, { entity: term("a", "t1"), zone: "bottom", maxPanes: 6, now: 3 });
    expect(terminal.outcome).toBe("split");
    const dup = dropOnStage(terminal.state, { entity: term("a", "t1"), zone: "left", maxPanes: 6, now: 4 });
    expect(dup.outcome).toBe("focused_existing");
    expect(spacePanes(activeSpace(dup.state) as MuxSpace)).toHaveLength(3);
  });

  it("allows the same thread in two Spaces (cross-Space membership)", () => {
    const one = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    const two = createSpace(one, chat("a"), chat("c"));
    expect(two.spaces).toHaveLength(2);
    expect(two.spaces.every((space) => paneForEntity(space, chat("a")) !== null)).toBe(true);
  });

  it("a click on an item outside the active Space shows the single view and keeps every Space", () => {
    const state = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    const inside = openEntity(state, chat("a"), 5);
    expect(inside.outcome).toBe("focused_in_space");
    expect(focusedEntity(activeSpace(inside.state) as MuxSpace)).toEqual(chat("a"));
    const outside = openEntity(inside.state, chat("c"), 6);
    expect(outside.outcome).toBe("single");
    expect(outside.state.activeSpaceId).toBeNull();
    expect(outside.state.spaces).toEqual(inside.state.spaces);
  });

  it("focusing a pane inside a zoomed Space leaves the zoom (click on a sibling)", () => {
    const base = createMuxLayout(contentOf(chat("a")));
    const split = splitPane(base, base.focusedPaneId, "right", contentOf(chat("b"))).state;
    const zoomed = toggleMaximizePane(split, split.focusedPaneId);
    expect(zoomed.maximizedPaneId).not.toBeNull();
    expect(focusPane(zoomed, base.focusedPaneId).maximizedPaneId).toBeNull();
  });
});

describe("auto-naming", () => {
  it("names a Space TitleA · TitleB from the root's two sides, each part at most 12 characters", () => {
    const state = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    expect(namePart("Alpha refactor plan")).toBe("Alpha refac\u2026");
    expect(Array.from(namePart("Alpha refactor plan"))).toHaveLength(12);
    expect(autoSpaceName(state.spaces[0] as MuxSpace, titleOf)).toBe("Alpha refac\u2026 \u00b7 Beta");
  });

  it("rename locks the name; an empty rename hands it back to auto-naming", () => {
    const named = applyAutoNames(createSpace(EMPTY_SPACES, chat("a"), chat("b")), titleOf);
    const id = (named.spaces[0] as MuxSpace).id;
    const renamed = renameSpace(named, id, "  Release  ");
    expect(renamed.spaces[0]).toMatchObject({ name: "Release", isCustomName: true });
    expect(applyAutoNames(renamed, () => "Other")).toBe(renamed);
    const unlocked = renameSpace(renamed, id, "   ");
    expect(unlocked.spaces[0]?.isCustomName).toBe(false);
    expect(applyAutoNames(unlocked, titleOf).spaces[0]?.name).toBe("Alpha refac\u2026 \u00b7 Beta");
  });

  it("debounces auto-naming by 500ms after the last change", () => {
    const clock = fakeTimers();
    const store = createSpacesStore({ storage: null, ...clock.deps });
    store.setTitleSource(titleOf);
    store.drop({ entity: chat("b"), zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    clock.advance(499);
    expect(store.getSnapshot().spaces.spaces[0]?.name).toBe("");
    store.setTitleSource((e) => (e.kind === "chat" && e.threadKey === "a" ? "Renamed A" : titleOf(e)));
    clock.advance(499);
    expect(store.getSnapshot().spaces.spaces[0]?.name).toBe("");
    clock.advance(1);
    expect(store.getSnapshot().spaces.spaces[0]?.name).toBe("Renamed A \u00b7 Beta");
  });
});

describe("detach, dissolve and undo", () => {
  it("closing a pane only detaches it; one pane left dissolves the Space into that pane's single view", () => {
    const clock = fakeTimers();
    const store = createSpacesStore({ storage: null, ...clock.deps });
    store.drop({ entity: chat("b"), zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    store.drop({ entity: term("a", "t1"), zone: "bottom", maxPanes: 6 });
    const space = activeSpace(store.getSnapshot().spaces) as MuxSpace;
    expect(spacePanes(space)).toHaveLength(3);
    const first = store.detach(space.id, paneForEntity(space, term("a", "t1")) as string);
    expect(first).toMatchObject({ dissolved: false, dissolvedTo: null });
    const after = activeSpace(store.getSnapshot().spaces) as MuxSpace;
    const second = store.detach(after.id, paneForEntity(after, chat("b")) as string);
    expect(second).toMatchObject({ dissolved: true, dissolvedTo: chat("a") });
    expect(store.getSnapshot().spaces).toMatchObject({ spaces: [], activeSpaceId: null });
  });

  it("dissolve this Space offers Undo for 6 seconds and restores it in place", () => {
    const clock = fakeTimers();
    const store = createSpacesStore({ storage: null, ...clock.deps });
    store.drop({ entity: chat("b"), zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    store.showSingle();
    store.drop({ entity: chat("d"), zone: "right", singleEntity: chat("c"), maxPanes: 6 });
    const before = store.getSnapshot().spaces;
    const result = store.dissolve(before.activeSpaceId as string);
    expect(result.singleEntity).toEqual(chat("d"));
    expect(store.getSnapshot().spaces.spaces).toHaveLength(1);
    expect(store.getSnapshot().notice).toMatchObject({ kind: "undo", count: 1 });
    clock.advance(5_999);
    store.undo();
    expect(store.getSnapshot().spaces).toEqual(before);
    expect(store.getSnapshot().notice).toBeNull();
  });

  it("Undo is gone after 6 seconds; dissolve all removes every Space", () => {
    const clock = fakeTimers();
    const store = createSpacesStore({ storage: null, ...clock.deps });
    store.drop({ entity: chat("b"), zone: "right", singleEntity: chat("a"), maxPanes: 6 });
    store.showSingle();
    store.drop({ entity: chat("d"), zone: "right", singleEntity: chat("c"), maxPanes: 6 });
    store.dissolveAll();
    expect(store.getSnapshot().notice).toMatchObject({ kind: "undo", count: 2 });
    clock.advance(6_000);
    expect(store.getSnapshot().notice).toBeNull();
    store.undo();
    expect(store.getSnapshot().spaces.spaces).toEqual([]);
  });
});

describe("8-Space cap", () => {
  it("refuses a 9th Space with a notice and never drops one silently; the action dissolves the oldest and splits", () => {
    const clock = fakeTimers();
    const store = createSpacesStore({ storage: null, ...clock.deps });
    for (let i = 0; i < MUX_MAX_SPACES; i++) {
      store.showSingle();
      clock.advance(10);
      store.drop({ entity: chat("x" + i), zone: "right", singleEntity: chat("y" + i), maxPanes: 6 });
    }
    // Space 0 was focused last, so Space 1 is now the oldest.
    store.activate(store.getSnapshot().spaces.spaces[0]?.id as string);
    store.showSingle();
    const before = store.getSnapshot().spaces;
    const refused = store.drop({ entity: chat("new"), zone: "right", singleEntity: chat("open"), maxPanes: 6 });
    expect(refused.outcome).toBe("space_cap");
    expect(store.getSnapshot().spaces).toBe(before);
    expect(store.getSnapshot().notice).toMatchObject({ kind: "cap" });
    const oldestId = before.spaces[1]?.id;
    expect(store.dissolveOldestAndDrop()?.outcome).toBe("created_space");
    const after = store.getSnapshot().spaces;
    expect(after.spaces).toHaveLength(MUX_MAX_SPACES);
    expect(after.spaces.some((s) => s.id === oldestId)).toBe(false);
    expect(spaceEntities(activeSpace(after) as MuxSpace)).toEqual([chat("open"), chat("new")]);
  });
});

describe("restart reconcile", () => {
  it("prunes deleted threads and expired terminals, never panes of an offline machine", () => {
    let state = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    state = dropOnStage(state, { entity: term("a", "t1"), zone: "bottom", maxPanes: 6, now: 2 }).state;
    state = dropOnStage(state, { entity: chat("remote:z"), zone: "left", maxPanes: 6, now: 3 }).state;
    const next = reconcileSpaces(state, {
      threadExists: (key) => (key === "b" || key === "remote:z" ? false : key === "a" ? true : null),
      terminalExists: () => false,
      machineOffline: (e) => e.threadKey.startsWith("remote:"),
    });
    const space = activeSpace(next) as MuxSpace;
    expect(spaceEntities(space).map((e) => e.threadKey).sort()).toEqual(["a", "remote:z"]);
  });

  it("keeps panes while existence is unknown and dissolves a Space left with one pane", () => {
    const state = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    expect(reconcileSpaces(state, { threadExists: () => null, terminalExists: () => null, machineOffline: () => false })).toBe(state);
    const gone = reconcileSpaces(state, { threadExists: (k) => k !== "b", terminalExists: () => null, machineOffline: () => false });
    expect(gone.spaces).toEqual([]);
    expect(gone.activeSpaceId).toBeNull();
  });
});

describe("persistence", () => {
  it("round-trips the v1 schema and restores from storage", () => {
    const storage = memoryStorage();
    const clock = fakeTimers();
    const store = createSpacesStore({ storage, ...clock.deps });
    store.drop({ entity: term("a", "t1"), zone: "bottom", singleEntity: chat("a"), maxPanes: 6 });
    const raw = storage.data.get(SPACES_STORAGE_KEY) as string;
    expect(JSON.parse(raw)).toMatchObject({ schema: "goat.spaces", version: 1 });
    expect(Object.keys(JSON.parse(raw).spaces[0]).sort()).toEqual(["activePaneId", "id", "isCustomName", "lastFocusedAt", "layoutTree", "name"]);
    const reopened = createSpacesStore({ storage, ...clock.deps });
    expect(reopened.getSnapshot().spaces).toEqual(store.getSnapshot().spaces);
    store.dissolveAll();
    expect(storage.data.has(SPACES_STORAGE_KEY)).toBe(false);
  });

  it("treats stored data as untrusted: garbage gives no Spaces, a one-pane Space is dropped, at most 8 are kept", () => {
    expect(parseSpaces("{not json")).toEqual(EMPTY_SPACES);
    expect(parseSpaces(JSON.stringify({ schema: "goat.spaces", version: 2, spaces: [] }))).toEqual(EMPTY_SPACES);
    let state: SpacesState = EMPTY_SPACES;
    for (let i = 0; i < 8; i++) state = createSpace(state, chat("a" + i), chat("b" + i), i);
    const nine = JSON.parse(serializeSpaces(state));
    nine.spaces.push({ ...nine.spaces[0], id: "space-extra" });
    nine.spaces.push({ ...nine.spaces[0], id: "lonely", layoutTree: createMuxLayout(contentOf(chat("z"))) });
    const parsed = parseSpaces(JSON.stringify(nine));
    expect(parsed.spaces).toHaveLength(8);
    expect(parsed.spaces.some((s) => s.id === "lonely" || s.id === "space-extra")).toBe(false);
  });

  it("hides the SPACES section with zero Spaces and below a 768pt viewport", () => {
    const state = createSpace(EMPTY_SPACES, chat("a"), chat("b"));
    expect(spacesVisible(EMPTY_SPACES, 1440)).toBe(false);
    expect(spacesVisible(state, 767)).toBe(false);
    expect(spacesVisible(state, 768)).toBe(true);
  });
});

