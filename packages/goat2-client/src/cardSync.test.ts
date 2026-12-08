import type { CardCursor, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  GOAT2_PUSH_CAPABILITY,
  PHONE_PUSH_COALESCE_MS,
  applyCardCursorCaughtUp,
  cardRevision,
  cardSnoozed,
  cardsSettled,
  changedCardKeys,
  createPersistThrottle,
  isEndedCardStatus,
  isPublishedReplacement,
  isStaleCardUpdate,
  launcherChange,
  makeLauncherOwnerIndex,
  mergeCardCursor,
  publishCardRevision,
  removeRemoteFromCardCursor,
  type SnoozeFields,
} from "./cardSync.ts";
import type { TimerPort } from "./ports.ts";

const remote = (nodeId: string, cardSeq: number, epoch = `ep-${nodeId}`) => ({ nodeId, epoch, cardSeq });

function makeCard(id: string, extra: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "human",
    title: id,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-08T00:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...extra,
  } as ThreadCard;
}

describe("cardSync cursor & card-state helpers", () => {
  it("merges delta cursors in code-unit nodeId order and preserves full-cursor reference identity", () => {
    expect(GOAT2_PUSH_CAPABILITY).toBe("push/1");
    expect(PHONE_PUSH_COALESCE_MS).toBe(300);

    const held: CardCursor = { epoch: "ep", cardSeq: 3, remotes: [remote("a", 1), remote("c", 7)] };
    const delta: CardCursor = { epoch: "ep", cardSeq: 5, remotes: [remote("c", 9), remote("B", 2)] };
    expect(mergeCardCursor(held, delta)).toEqual({
      epoch: "ep",
      cardSeq: 5,
      remotes: [remote("B", 2), remote("a", 1), remote("c", 9)],
    });
    expect(mergeCardCursor(null, { epoch: "ep", cardSeq: 1 })).toEqual({ epoch: "ep", cardSeq: 1 });
    expect("remotes" in mergeCardCursor({ epoch: "ep", cardSeq: 1 }, { epoch: "ep", cardSeq: 2 })).toBe(false);

    // applyCardCursorCaughtUp: delta=true merges; delta=false/undefined returns exact cursor reference.
    expect(applyCardCursorCaughtUp(held, delta, true)).toEqual(mergeCardCursor(held, delta));
    const whole: CardCursor = { epoch: "ep2", cardSeq: 10 };
    expect(applyCardCursorCaughtUp(held, whole, false)).toBe(whole);
    expect(applyCardCursorCaughtUp(held, whole, undefined)).toBe(whole);
  });

  it("removes a remote from a card cursor while preserving exact reference identity on no-op", () => {
    expect(removeRemoteFromCardCursor(null, "m1")).toBeNull();
    const noRemotes: CardCursor = { epoch: "e1", cardSeq: 5 };
    expect(removeRemoteFromCardCursor(noRemotes, "m1")).toBe(noRemotes);

    const withTwo: CardCursor = { epoch: "e1", cardSeq: 5, remotes: [remote("m1", 2), remote("m2", 4)] };
    expect(removeRemoteFromCardCursor(withTwo, "m-absent")).toBe(withTwo);

    const afterOne = removeRemoteFromCardCursor(withTwo, "m1");
    expect(afterOne).toEqual({ epoch: "e1", cardSeq: 5, remotes: [remote("m2", 4)] });

    const afterBoth = removeRemoteFromCardCursor(afterOne, "m2");
    expect(afterBoth).toEqual({ epoch: "e1", cardSeq: 5 });
    expect(afterBoth !== null && "remotes" in afterBoth).toBe(false);
  });

  it("checks stale cards (strictly older only), ended statuses, and settled state", () => {
    expect(isStaleCardUpdate(undefined, { cardSeq: 0 })).toBe(false);
    expect(isStaleCardUpdate({ cardSeq: 5 }, { cardSeq: 4 })).toBe(true);
    expect(isStaleCardUpdate({ cardSeq: 5 }, { cardSeq: 5 })).toBe(false);
    expect(isStaleCardUpdate({ cardSeq: 5 }, { cardSeq: 6 })).toBe(false);

    expect(isEndedCardStatus("idle")).toBe(true);
    expect(isEndedCardStatus("queued")).toBe(true);
    expect(isEndedCardStatus("failed")).toBe(true);
    expect(isEndedCardStatus("running")).toBe(false);
    expect(isEndedCardStatus("needs_you")).toBe(false);

    expect(cardsSettled({ cardsCaughtUp: false })).toBe(false);
    expect(cardsSettled({ cardsCaughtUp: true })).toBe(true);
    expect(cardsSettled({ cardsCaughtUp: true, machinesReplaying: [] })).toBe(true);
    expect(cardsSettled({ cardsCaughtUp: true, machinesReplaying: ["m1"] })).toBe(false);
  });

  it("evaluates cardSnoozed across question, approval, failed-run, and invalid-time boundaries", () => {
    const NOW = Date.parse("2026-12-08T00:00:00Z");
    const at = (deltaSec: number) => new Date(NOW + deltaSec * 1000).toISOString();
    const base = (over: Partial<SnoozeFields> = {}): SnoozeFields => ({
      status: "idle",
      snoozedUntil: at(60),
      snoozedAt: at(-10),
      ...over,
    });

    expect(cardSnoozed(base(), NOW)).toBe(true);
    expect(cardSnoozed(base({ snoozedUntil: at(0) }), NOW)).toBe(false);
    expect(cardSnoozed(base({ snoozedUntil: "invalid" }), NOW)).toBe(false);
    expect(cardSnoozed(base({ needsYou: { kind: "question" }, needsYouAt: at(-20), openAsks: 1 }), NOW)).toBe(true);
    expect(cardSnoozed(base({ needsYou: { kind: "question" }, needsYouAt: at(-5), openAsks: 1 }), NOW)).toBe(false);
    expect(cardSnoozed(base({ needsYou: { kind: "question" }, needsYouAt: at(-20), openAsks: 2 }), NOW)).toBe(false);
    expect(cardSnoozed(base({ needsYou: { kind: "approval" }, needsYouAt: at(-20) }), NOW)).toBe(false);
    expect(cardSnoozed(base({ status: "failed", latestRunCompletedAt: at(-20) }), NOW)).toBe(true);
    expect(cardSnoozed(base({ status: "failed", latestRunCompletedAt: at(-5) }), NOW)).toBe(false);
    expect(cardSnoozed(base({ status: "failed", snoozedAt: null }), NOW)).toBe(false);
  });
});

describe("cardSync WeakMap card revisions", () => {
  it("tracks direct immutable predecessors and clears revisions on in-place or full replacement", () => {
    const a: Record<string, ThreadCard> = { t1: makeCard("t1") };
    const b: Record<string, ThreadCard> = { ...a, t2: makeCard("t2") };
    const c: Record<string, ThreadCard> = { ...b, t3: makeCard("t3") };

    expect(isPublishedReplacement(a)).toBe(false);
    const revA = cardRevision(a);
    expect(cardRevision(a)).toBe(revA);

    publishCardRevision(a, b, new Set(["t2"]));
    expect(isPublishedReplacement(b)).toBe(true);
    expect(changedCardKeys(a, b)).toEqual(["t2"]);

    publishCardRevision(b, c, new Set(["t3"]));
    expect(changedCardKeys(b, c)).toEqual(["t3"]);
    // Only direct predecessors return authoritative changed keys.
    expect(changedCardKeys(a, c)).toBeNull();

    // Passing previous === next or ids === null deletes the revision entry.
    publishCardRevision(c, c, new Set(["t3"]));
    expect(isPublishedReplacement(c)).toBe(false);
    expect(changedCardKeys(b, c)).toBeNull();

    publishCardRevision(a, b, null);
    expect(isPublishedReplacement(b)).toBe(false);
    expect(changedCardKeys(a, b)).toBeNull();
  });
});

describe("createPersistThrottle", () => {
  it("writes leading immediately, coalesces trailing writes, flushes on close, and resumes after close", () => {
    let nextHandle = 1;
    const scheduled = new Map<number, { readonly cb: () => void; readonly ms: number }>();
    const cleared: number[] = [];
    const timers: TimerPort<number> = {
      setTimeout: (cb, ms) => {
        const id = nextHandle++;
        scheduled.set(id, { cb, ms });
        return id;
      },
      clearTimeout: (id) => {
        cleared.push(id);
        scheduled.delete(id);
      },
    };
    let writes = 0;
    const throttle = createPersistThrottle(() => {
      writes += 1;
    }, 2_000, timers);

    // Leading write runs immediately and starts a cooling window.
    throttle.request();
    expect(writes).toBe(1);
    expect(scheduled.size).toBe(1);

    // Multiple requests during cooling coalesce into one trailing write.
    throttle.request();
    throttle.request();
    expect(writes).toBe(1);

    const [firstId] = scheduled.keys();
    const first = firstId !== undefined ? scheduled.get(firstId) : undefined;
    expect(firstId).toBeDefined();
    expect(first).toBeDefined();
    if (firstId !== undefined) scheduled.delete(firstId);
    expect(first?.ms).toBe(2_000);
    first?.cb();
    expect(writes).toBe(2);
    // Trailing write starts a fresh cooling window.
    expect(scheduled.size).toBe(1);

    // Window expires with no pending request -> idle.
    const [secondId] = scheduled.keys();
    const second = secondId !== undefined ? scheduled.get(secondId) : undefined;
    if (secondId !== undefined) scheduled.delete(secondId);
    second?.cb();
    expect(writes).toBe(2);
    expect(scheduled.size).toBe(0);

    // Close while idle does nothing.
    throttle.close();
    expect(writes).toBe(2);

    // Request + pending request + close -> clears timer and flushes pending write once.
    throttle.request();
    throttle.request();
    expect(writes).toBe(3);
    const [activeId] = scheduled.keys();
    throttle.close();
    expect(cleared).toContain(activeId);
    expect(scheduled.size).toBe(0);
    expect(writes).toBe(4);

    // Subsequent request after close starts fresh immediately.
    throttle.request();
    expect(writes).toBe(5);
    expect(scheduled.size).toBe(1);
    throttle.close();
    expect(writes).toBe(5);
  });

  it("handles a TimerPort returning null handles without treating them as idle", () => {
    let pendingCb: (() => void) | null = null;
    let clearCount = 0;
    const nullTimers: TimerPort<null> = {
      setTimeout: (cb) => {
        pendingCb = cb;
        return null;
      },
      clearTimeout: () => {
        clearCount += 1;
        pendingCb = null;
      },
    };
    let writes = 0;
    const throttle = createPersistThrottle(() => {
      writes += 1;
    }, 100, nullTimers);

    throttle.request();
    throttle.request();
    expect(writes).toBe(1);
    expect(pendingCb).not.toBeNull();

    throttle.close();
    expect(clearCount).toBe(1);
    expect(writes).toBe(2);
  });
});

describe("launcher ownership & launcherChange", () => {
  it("resolves local, known-remote, unique-holder fallback, and ambiguous fail-closed owners", () => {
    const localParent = makeCard("p-local");
    const remoteM1 = makeCard("p-unique", { machine: { nodeId: "m1", name: "M1" } });
    const dupM1 = makeCard("p-dup", { machine: { nodeId: "m1", name: "M1" } });
    const dupM2 = makeCard("p-dup", { machine: { nodeId: "m2", name: "M2" } });

    const index = makeLauncherOwnerIndex([localParent, remoteM1, dupM1, dupM2], {
      hostNodeId: "host-node",
      environmentId: "env-local",
    });

    // Empty env -> child's machine.
    expect(index.ownerOf({ threadId: "p-local", environmentId: null }, { machine: { nodeId: "m1" } })).toBe("m1");
    expect(index.ownerOf({ threadId: "p-local" }, { machine: null })).toBeNull();
    // Local aliases -> null.
    expect(index.ownerOf({ threadId: "p-local", environmentId: "goat2-local" }, {})).toBeNull();
    expect(index.ownerOf({ threadId: "p-local", environmentId: "host-node" }, {})).toBeNull();
    expect(index.ownerOf({ threadId: "p-local", environmentId: "env-local" }, {})).toBeNull();
    // Known remote node -> that node.
    expect(index.ownerOf({ threadId: "any", environmentId: "m1" }, {})).toBe("m1");
    // Unknown pen node id -> unique remote holder fallback.
    expect(index.ownerOf({ threadId: "p-unique", environmentId: "pen-unknown" }, {})).toBe("m1");
    // Ambiguous thread id across two machines -> undefined (fail closed).
    expect(index.ownerOf({ threadId: "p-dup", environmentId: "pen-unknown" }, {})).toBeUndefined();
    // Unknown id whose launcher thread is held here -> this host (a host names itself by its Pen 2 id).
    expect(index.ownerOf({ threadId: "p-local", environmentId: "pen-unknown" }, {})).toBeNull();
    // Unknown id whose launcher thread no machine holds -> undefined (never taken for this host).
    expect(index.ownerOf({ threadId: "p-nowhere", environmentId: "pen-unknown" }, {})).toBeUndefined();

    // Removing one duplicate resolves the ambiguity.
    index.remove(dupM2);
    expect(index.ownerOf({ threadId: "p-dup", environmentId: "pen-unknown" }, {})).toBe("m1");

    // launcherChange surfaces children whose launcher thread arrived or whose launcher machine flipped.
    const launchedChild = makeCard("child-1", {
      launchedBy: { kind: "launch", threadId: "p-unique", environmentId: "pen-unknown", environmentLabel: "M1", threadTitle: "P" },
    });
    const moved = launcherChange([localParent, remoteM1, launchedChild], [remoteM1]);
    expect(moved.children.map((c) => c.id)).toEqual(["child-1"]);
    expect(moved.parents).toEqual(
      expect.arrayContaining([
        { threadId: "p-unique", nodeId: null },
        { threadId: "p-unique", nodeId: "pen-unknown" },
        { threadId: "p-unique", nodeId: "m1" },
      ]),
    );
  });
});
