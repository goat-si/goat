// sideChatTabs.ts and the side chat tab actions of the adapted rightPanelStore.ts (P3-T, PRD part3/side-chat.md sections 4, 7).
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { afterEach, describe, expect, it } from "vitest";
import { makeThreadFixture } from "../test-fixtures";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import {
  listArchivedSideChatThreads,
  listSideChatThreads,
  nextSideChatTitle,
  permanentSideChatLabels,
  restoreSideChatCommand,
  retireSideChatCommand,
  SIDE_CHAT_SUMMARY_MAX_CHARS,
  sideChatAutoSummary,
  sideChatHasMessages,
  sideChatNumber,
  truncateSideChatSummary,
} from "./sideChatTabs";

const parentId = ThreadId.make("main");
const parentRef = scopeThreadRef(makeThreadFixture({ id: parentId }).environmentId, parentId);
const side = (id: string, title: string, extra: Record<string, unknown> = {}) =>
  makeThreadFixture({ id: ThreadId.make(id), title, sideChatOf: parentId, ...extra });

describe("side chat numbering", () => {
  it("names the next tab one past the largest live number, so a closed Side 1 is not reused while Side 2 lives", () => {
    expect(nextSideChatTitle([])).toBe("Side 1");
    expect(nextSideChatTitle([{ title: "Side 2" }])).toBe("Side 3");
    expect(nextSideChatTitle([{ title: "Side 1" }, { title: "Side 7" }, { title: "Side chat: Fix the build" }])).toBe("Side 8");
    expect(sideChatNumber("Side 12")).toBe(12);
    expect(sideChatNumber("Side 0")).toBeNull();
    expect(sideChatNumber("Side chat: x")).toBeNull();
  });

  it("lists the parent's live side chats by number, older unnumbered ones first", () => {
    const shells = [
      side("c", "Side 10"),
      side("a", "Side 2"),
      side("old", "Side chat: Fix the build"),
      side("gone", "Side 1", { archivedAt: "2026-11-29T00:00:00.000Z" }),
      makeThreadFixture({ id: ThreadId.make("other"), title: "Side 1" }),
    ];
    expect(listSideChatThreads(shells, parentRef).map((shell) => shell.id)).toEqual(["old", "a", "c"]);
  });

  it("computes 40-char auto-summaries from custom titles, first user prompt, or latest answer", () => {
    const longTitle = "Investigate why token refresh retries twice after background sleep mode";
    const summary = sideChatAutoSummary({ title: longTitle, latestAnswerExcerpt: "ignored" });
    expect(summary).not.toBeNull();
    expect([...summary!].length).toBeLessThanOrEqual(SIDE_CHAT_SUMMARY_MAX_CHARS);
    expect(summary!.endsWith("…")).toBe(true);
    expect(summary).toBe("Investigate why token refresh retries t…");

    // "Side N" is not treated as a custom title: falls back to first user prompt, then latest answer.
    expect(
      sideChatAutoSummary(
        { title: "Side 1", latestAnswerExcerpt: "Answer fallback" },
        [
          { type: "thread.created" },
          { type: "input.accepted", from: { kind: "user" }, text: "  Explain   how   the cache warms up  " },
        ],
      ),
    ).toBe("Explain how the cache warms up");
    expect(sideChatAutoSummary({ title: "Side 2", latestAnswerExcerpt: "Short answer excerpt" })).toBe(
      "Short answer excerpt",
    );
    expect(sideChatAutoSummary({ title: "Side 2", latestAnswerExcerpt: "**Done** [PR](url)" })).toBe("Done PR");
    expect(sideChatAutoSummary({ title: "Side 3", latestAnswerExcerpt: "" })).toBeNull();
    expect(truncateSideChatSummary("short", 40)).toBe("short");
  });

  it("keeps permanent Side N labels even when a side chat gets a verbose title and lists archived side chats newest first", () => {
    const cards = {
      s1: { id: "s1", title: "Verbose auto title for first side chat", sideChatOf: "main", archivedAt: "2026-12-01T10:00:00.000Z", updatedAt: "2026-12-01T09:00:00.000Z" },
      s2: { id: "s2", title: "Side 2", sideChatOf: "main", archivedAt: "2026-12-01T11:00:00.000Z", updatedAt: "2026-12-01T09:05:00.000Z" },
      s3: { id: "s3", title: "Side 3", sideChatOf: "main", archivedAt: null, updatedAt: "2026-12-01T09:10:00.000Z" },
    };
    const labels = permanentSideChatLabels(cards, "main", new Map([["s1", "Side 1"]]));
    expect(labels.get("s1")).toBe("Side 1");
    expect(labels.get("s2")).toBe("Side 2");
    expect(labels.get("s3")).toBe("Side 3");
    expect(listArchivedSideChatThreads(cards, "main").map((c) => c.id)).toEqual(["s2", "s1"]);
    expect(retireSideChatCommand("s1")).toEqual({ type: "archive_thread", threadId: "s1", archived: true });
    expect(restoreSideChatCommand("s1")).toEqual({ type: "archive_thread", threadId: "s1", archived: false });
  });
});

it("counts a side chat as talked to once it has an answer, a run, an unsent message or a user message", () => {
  const card = { latestAnswerExcerpt: "", status: "idle" } as const;
  expect(sideChatHasMessages(card, [{ type: "thread.created" }], false)).toBe(false);
  expect(sideChatHasMessages(undefined, undefined, false)).toBe(false);
  expect(sideChatHasMessages(card, [{ type: "thread.created" }, { type: "input.accepted" }], false)).toBe(true);
  expect(sideChatHasMessages(card, undefined, true)).toBe(true);
  expect(sideChatHasMessages({ ...card, latestAnswerExcerpt: "Yes." }, undefined, false)).toBe(true);
  expect(sideChatHasMessages({ ...card, status: "running" }, undefined, false)).toBe(true);
});

describe("rightPanelStore side chat tabs", () => {
  const ref = parentRef;
  const panel = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
  afterEach(() => useRightPanelStore.setState({ byThreadKey: {} }));

  it("opens one tab per side chat and activates it", () => {
    const store = useRightPanelStore.getState();
    store.openSideChat(ref, { threadId: "s1", title: "Side 1" });
    store.openSideChat(ref, { threadId: "s2", title: "Side 2" });
    store.openSideChat(ref, { threadId: "s1", title: "Side 1" });
    expect(panel()).toMatchObject({
      isOpen: true,
      activeSurfaceId: "side-chat:s1",
      surfaces: [
        { id: "side-chat:s1", kind: "side-chat", threadId: "s1", title: "Side 1" },
        { id: "side-chat:s2", kind: "side-chat", threadId: "s2", title: "Side 2" },
      ],
    });
  });

  it("reconciles tabs with the live side chats: adds missing ones closed, renames, drops gone ones and v1's singleton", () => {
    const store = useRightPanelStore.getState();
    store.open(ref, "side-chat");
    store.openSideChat(ref, { threadId: "s1", title: "Side 1" });
    store.openSideChat(ref, { threadId: "s2", title: "Side 2" });
    store.openSideChat(ref, { threadId: "pending", title: "Side 3" });
    store.close(ref);
    store.reconcileSideChatSurfaces(ref, [{ threadId: "s2", title: "Renamed" }, { threadId: "s4", title: "Side 4" }], new Set(["s1"]));
    expect(panel().isOpen).toBe(false);
    expect(panel().surfaces.map((surface) => [surface.id, "title" in surface ? surface.title : null])).toEqual([
      ["side-chat:s2", "Renamed"],
      ["side-chat:pending", "Side 3"],
      ["side-chat:s4", "Side 4"],
    ]);
    // The active tab (Side 3, "pending") is still there; nothing changes on a second identical reconcile.
    expect(panel().activeSurfaceId).toBe("side-chat:pending");
    const before = useRightPanelStore.getState();
    store.reconcileSideChatSurfaces(ref, [{ threadId: "s2", title: "Renamed" }, { threadId: "s4", title: "Side 4" }], new Set(["s1"]));
    expect(useRightPanelStore.getState()).toBe(before);
  });

  it("moves the active tab to its neighbour when the active side chat is gone, and hides an emptied panel", () => {
    const store = useRightPanelStore.getState();
    store.openSideChat(ref, { threadId: "s1", title: "Side 1" });
    store.openSideChat(ref, { threadId: "s2", title: "Side 2" });
    store.activateSurface(ref, "side-chat:s1");
    store.reconcileSideChatSurfaces(ref, [{ threadId: "s2", title: "Side 2" }], new Set(["s1"]));
    expect(panel()).toMatchObject({ isOpen: true, activeSurfaceId: "side-chat:s2" });
    store.reconcileSideChatSurfaces(ref, [], new Set(["s2"]));
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref)).toMatchObject({ isOpen: false, surfaces: [] });
  });

  it("places side chat tabs that arrive late in number order, keeping other tabs and a person's reorder in place", () => {
    const store = useRightPanelStore.getState();
    const ids = () => panel().surfaces.map((surface) => surface.id);
    store.open(ref, "diff");
    store.reconcileSideChatSurfaces(ref, [{ threadId: "s3", title: "Side 3" }], new Set());
    store.open(ref, "files");
    store.reconcileSideChatSurfaces(ref, [{ threadId: "s1", title: "Side 1" }, { threadId: "s3", title: "Side 3" }], new Set());
    expect(ids()).toEqual(["diff", "side-chat:s1", "side-chat:s3", "files"]);
    store.reconcileSideChatSurfaces(
      ref,
      [1, 2, 3, 5].map((n) => ({ threadId: "s" + n, title: "Side " + n })),
      new Set(),
    );
    expect(ids()).toEqual(["diff", "side-chat:s1", "side-chat:s2", "side-chat:s3", "files", "side-chat:s5"]);
    // A person moved Side 3 first; a late Side 4 goes before the next higher tab (Side 5), and nothing is reshuffled.
    store.moveSurface(ref, "side-chat:s3", 0);
    store.reconcileSideChatSurfaces(
      ref,
      [1, 2, 3, 4, 5].map((n) => ({ threadId: "s" + n, title: "Side " + n })),
      new Set(),
    );
    expect(ids()).toEqual(["side-chat:s3", "diff", "side-chat:s1", "side-chat:s2", "files", "side-chat:s4", "side-chat:s5"]);
  });

  it("never swaps permanent Side N labels when a restored side chat receives a newer updatedAt", async () => {
    const { permanentSideChatLabels } = await import("./sideChatTabs");
    const remembered = new Map<string, string>([
      ["s-old", "Side 1"],
      ["s-new", "Side 2"],
    ]);
    const before = permanentSideChatLabels(
      {
        "s-old": { id: "s-old", title: "Side 1", sideChatOf: "parent", updatedAt: "2026-11-30T10:00:00Z" },
        "s-new": { id: "s-new", title: "Side 2", sideChatOf: "parent", updatedAt: "2026-11-30T10:01:00Z" },
      },
      "parent",
      remembered,
    );
    const afterRestore = permanentSideChatLabels(
      {
        "s-old": { id: "s-old", title: "Auto-titled question", sideChatOf: "parent", updatedAt: "2026-11-30T10:09:00Z" },
        "s-new": { id: "s-new", title: "Side 2", sideChatOf: "parent", updatedAt: "2026-11-30T10:01:00Z" },
      },
      "parent",
      remembered,
    );
    expect(before.get("s-old")).toBe("Side 1");
    expect(before.get("s-new")).toBe("Side 2");
    expect(afterRestore.get("s-old")).toBe("Side 1");
    expect(afterRestore.get("s-new")).toBe("Side 2");
  });
});
