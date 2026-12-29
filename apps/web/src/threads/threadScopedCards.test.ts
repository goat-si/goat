import { describe, expect, it } from "vitest";
import { publishCardRevision } from "../host/cardRevisions.ts";
import type { ThreadCard } from "../host/wire.ts";
import { blankCard } from "../host/fakeHost.ts";
import { threadScopedCardsEqual } from "./threadScopedCards.ts";

const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({ ...blankCard(id, "user", id, "2026-12-04T00:00:00.000Z", { botId: null, parent: null, model: "m", cwd: "/w" }), ...patch });
const launch = (threadId: string) => ({ kind: "launch" as const, threadId, environmentId: null, environmentLabel: null, threadTitle: null });
const touched = (c: ThreadCard): ThreadCard => ({ ...c, updatedAt: "2026-12-04T00:00:01.000Z" });

describe("threadScopedCardsEqual", () => {
  const open = card("open", { parent: { threadId: "parent" } as ThreadCard["parent"], launchedBy: launch("launcher") });
  const base: Record<string, ThreadCard> = {
    open, parent: card("parent"), launcher: card("launcher"), other: card("other"),
    child: card("child", { parent: { threadId: "open" } as ThreadCard["parent"] }),
    launched: card("launched", { launchedBy: launch("open") }),
    side: card("side", { sideChatOf: "open" }),
    sideChild: card("sideChild", { parent: { threadId: "side" } as ThreadCard["parent"] }),
    otherChild: card("otherChild", { launchedBy: launch("other") }),
  };
  const equal = threadScopedCardsEqual(open);
  const change = (key: string) => ({ ...base, [key]: touched(base[key]!) });

  it("keeps the map when only unrelated threads change", () => {
    expect(equal(base, change("other"))).toBe(true);
    expect(equal(base, change("otherChild"))).toBe(true);
  });
  it("updates for the open thread, the threads it names, and its children, launches and side chats", () => {
    for (const key of ["open", "parent", "launcher", "child", "launched", "side", "sideChild"]) expect(equal(base, change(key)), key).toBe(false);
  });
  it("updates when a card is added or removed, and when an unrelated card becomes related", () => {
    expect(equal(base, { ...base, fresh: card("fresh") })).toBe(false);
    const { other: _, ...without } = base;
    expect(equal(base, without)).toBe(false);
    expect(equal(base, { ...base, other: { ...base.other!, parent: { threadId: "open" } as ThreadCard["parent"] } })).toBe(false);
  });
  // Part 3 #4: GOAT 1 holds a running thread's shell through streaming ticks (threadShell.ts:120-147 @ 916b5ccc1b2).
  const running = (c: ThreadCard): ThreadCard => ({ ...c, status: "running", activeRunId: "run-" + c.id, latestAnswerExcerpt: "Working." });
  const tick = (c: ThreadCard, n = 1): ThreadCard => ({ ...c, updatedAt: "2026-12-04T00:00:0" + n + ".000Z", appliedSeq: c.appliedSeq + n, cardSeq: c.cardSeq + n, latestAnswerExcerpt: "Working, step " + n + "." });
  const live: Record<string, ThreadCard> = { ...base, child: running(base.child!), launched: running(base.launched!), sideChild: running(base.sideChild!), side: running(base.side!) };
  it("keeps the map through a running child's or launched thread's streaming tick", () => {
    for (const key of ["child", "launched", "sideChild"]) expect(equal(live, { ...live, [key]: tick(live[key]!) }), key).toBe(true);
  });
  it("keeps the map through a streaming tick decoded from its own frame (new nested objects, same values)", () => {
    const decoded = JSON.parse(JSON.stringify(tick(live.child!))) as ThreadCard;
    expect(decoded.engine).not.toBe(live.child!.engine);
    expect(equal(live, { ...live, child: decoded })).toBe(true);
    const moved = JSON.parse(JSON.stringify({ ...tick(live.child!), engine: { ...live.child!.engine, modelSelection: { ...live.child!.engine.modelSelection, model: "other" } } })) as ThreadCard;
    expect(equal(live, { ...live, child: moved })).toBe(false);
  });
  it("updates when a running child's status, run, title, needs-you or first answer changes", () => {
    const child = live.child!;
    const changes: Array<[string, ThreadCard]> = [
      ["finished", (({ activeRunId: _ended, ...idle }) => ({ ...idle, status: "idle" as const, latestRunOutcome: "completed" as const }))(tick(child))],
      ["title", { ...tick(child), title: "Renamed" }],
      ["needs you", { ...tick(child), needsYou: { kind: "approval", count: 1 } as unknown as ThreadCard["needsYou"] }],
      ["archived", { ...tick(child), archivedAt: "2026-12-04T00:00:05.000Z" }],
      ["first answer", { ...tick({ ...child, latestAnswerExcerpt: "" }), latestAnswerExcerpt: "First words." }],
    ];
    for (const [label, next] of changes) expect(equal(label === "first answer" ? { ...live, child: { ...child, latestAnswerExcerpt: "" } } : live, { ...live, child: next }), label).toBe(false);
  });
  it("updates for the streaming tick of the open thread, a side chat, a named thread or an idle child", () => {
    const openLive = running(open);
    const withOpen = { ...live, open: openLive, parent: running(base.parent!) };
    expect(threadScopedCardsEqual(openLive)(withOpen, { ...withOpen, open: tick(openLive) })).toBe(false);
    expect(equal(live, { ...live, side: tick(live.side!) })).toBe(false);
    expect(equal(withOpen, { ...withOpen, parent: tick(withOpen.parent!) })).toBe(false);
    expect(equal(base, { ...base, child: tick(base.child!) })).toBe(false);
  });
  it("updates for every change on the new-thread draft", () => {
    expect(threadScopedCardsEqual(null)(base, change("other"))).toBe(false);
  });

  it("uses the O(k) changedCardKeys fast path without enumerating unrelated cards", () => {
    const big: Record<string, ThreadCard> = { open };
    for (let i = 0; i < 200; i += 1) big[`u-${i}`] = card(`u-${i}`);
    let ownKeysCalls = 0;
    const nextRaw = { ...big, "u-42": touched(big["u-42"]!) };
    const nextProxy = new Proxy(nextRaw, {
      ownKeys(target) {
        ownKeysCalls += 1;
        return Reflect.ownKeys(target);
      },
    });
    publishCardRevision(big, nextProxy, new Set(["u-42"]));
    expect(equal(big, nextProxy)).toBe(true);
    expect(ownKeysCalls).toBe(0);
  });
});
