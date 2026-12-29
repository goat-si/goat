import type { CardCursor, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  PHONE_PUSH_COALESCE_MS,
  applyCardCursorCaughtUp,
  cardRevision,
  cardsSettled,
  changedCardKeys,
  createPersistThrottle,
  isPublishedReplacement,
  isStaleCardUpdate,
  launcherChange,
  makeLauncherOwnerIndex,
  mergeCardCursor,
  publishCardRevision,
  removeRemoteFromCardCursor,
  sameCardValue,
} from "./cardSync.ts";
import type { TimerPort } from "./ports.ts";

const remote = (nodeId: string, cardSeq: number, epoch = `ep-${nodeId}`) => ({ nodeId, epoch, cardSeq });

function makeCard(id: string, extra: Partial<ThreadCard> = {}): ThreadCard {
  return { id, title: id, cardSeq: 1, ...extra } as ThreadCard;
}

describe("cardSync cursor & card-state helpers", () => {
  it("merges delta cursors in code-unit nodeId order and preserves full-cursor reference identity", () => {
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

  it("checks stale cards (strictly older only) and settled state", () => {
    expect(isStaleCardUpdate(undefined, { cardSeq: 0 })).toBe(false);
    expect(isStaleCardUpdate({ cardSeq: 5 }, { cardSeq: 4 })).toBe(true);
    expect(isStaleCardUpdate({ cardSeq: 5 }, { cardSeq: 5 })).toBe(false);
    expect(isStaleCardUpdate({ cardSeq: 5 }, { cardSeq: 6 })).toBe(false);

    expect(cardsSettled({ cardsCaughtUp: false })).toBe(false);
    expect(cardsSettled({ cardsCaughtUp: true })).toBe(true);
    expect(cardsSettled({ cardsCaughtUp: true, machinesReplaying: [] })).toBe(true);
    expect(cardsSettled({ cardsCaughtUp: true, machinesReplaying: ["m1"] })).toBe(false);
  });

  it("compares card values structurally only when numeric cardSeq matches", () => {
    const a = makeCard("t1", { cardSeq: 5 });
    const b = makeCard("t1", { cardSeq: 5 });
    expect(sameCardValue(a, a)).toBe(true);
    expect(sameCardValue(a, b)).toBe(true);
    expect(sameCardValue(undefined, b)).toBe(false);
    expect(sameCardValue(a, makeCard("t1", { cardSeq: 6 }))).toBe(false);
    expect(sameCardValue(a, makeCard("t1", { cardSeq: 5, title: "changed" }))).toBe(false);
    expect(sameCardValue(a, makeCard("t1", { cardSeq: 5, extraField: 1 } as never))).toBe(false);
    // Key order does not matter; nested array/object diffs, undefined-vs-missing keys, and NaN cardSeq are handled safely.
    expect(sameCardValue({ cardSeq: 5, a: 1, b: { x: [1, 2], y: "ok" } } as never, { b: { y: "ok", x: [1, 2] }, a: 1, cardSeq: 5 } as never)).toBe(true);
    expect(sameCardValue({ cardSeq: 5, b: { x: [1, 2] } } as never, { cardSeq: 5, b: { x: [1, 3] } } as never)).toBe(false);
    expect(sameCardValue({ cardSeq: 5, a: undefined } as never, { cardSeq: 5 } as never)).toBe(false);
    expect(sameCardValue({ cardSeq: Number.NaN } as never, { cardSeq: Number.NaN } as never)).toBe(false);
    // Partial mock cards without a numeric cardSeq must never short-circuit as equal.
    expect(sameCardValue({ title: "x" } as never, { title: "x" } as never)).toBe(false);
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
    const throttle = createPersistThrottle(() => { writes += 1; }, 2_000, timers);
    const expire = () => {
      const pending = scheduled.entries().next().value;
      if (!pending) throw new Error("No scheduled write");
      const [id, timer] = pending;
      expect(timer.ms).toBe(2_000);
      scheduled.delete(id);
      timer.cb();
    };

    throttle.request();
    expect(writes).toBe(1);
    expect(scheduled.size).toBe(1);

    throttle.request();
    throttle.request();
    expect(writes).toBe(1);

    expire();
    expect(writes).toBe(2);
    expect(scheduled.size).toBe(1);

    expire();
    expect(writes).toBe(2);
    expect(scheduled.size).toBe(0);

    throttle.close();
    expect(writes).toBe(2);

    throttle.request();
    throttle.request();
    expect(writes).toBe(3);
    const [activeId] = scheduled.keys();
    throttle.close();
    expect(cleared).toContain(activeId);
    expect(scheduled.size).toBe(0);
    expect(writes).toBe(4);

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
    const throttle = createPersistThrottle(() => { writes += 1; }, 100, nullTimers);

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
