import type { CardCursor, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  PHONE_PUSH_COALESCE_MS,
  applyCardCursorCaughtUp,
  createPersistThrottle,
  launcherChange,
  makeLauncherOwnerIndex,
  mergeCardCursor,
  removeRemoteFromCardCursor,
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
