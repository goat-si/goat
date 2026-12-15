import { describe, expect, it, vi } from "vite-plus/test";
import { FORGET_DIRECT_ADDRS_WAIT_MS, StalePenMachineAnswerError, createPenMachines, type PenMachine } from "./penMachines";

const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const machine: PenMachine = { nodeId, noisePub: "pub", relays: ["wss://relay.example"], phoneKeyRef: "goat.pen.key.old", pairedAt: 1 };

function gatedStorage() {
  const values = new Map<string, string>();
  let gate: Promise<void> | undefined;
  let blocked: () => void = () => {};
  return {
    values,
    /** The next write waits until release; waiting resolves once a write is held. */
    hold() {
      let open!: () => void;
      gate = new Promise((resolve) => { open = resolve; });
      const waiting = new Promise<void>((resolve) => { blocked = resolve; });
      return { waiting, release: () => { gate = undefined; open(); } };
    },
    storage: {
      getItem: async (key: string) => values.get(key) ?? null,
      setItem: async (key: string, value: string) => { const wait = gate; if (wait) { blocked(); await wait; } values.set(key, value); },
      removeItem: async (key: string) => { values.delete(key); },
    },
  };
}

describe("Pen machines", () => {
  it("merges the identity into a machine written by an earlier queued put", async () => {
    const s = gatedStorage();
    const targets: Array<{ phoneKeyRef: string }> = [];
    const machines = createPenMachines(s.storage, async (target) => { targets.push(target); }, async (relays) => [...relays]);
    await machines.put(machine);
    const held = s.hold();
    const replaced = machines.put({ ...machine, phoneKeyRef: "goat.pen.key.new" });
    await held.waiting;
    const completed = machines.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" });
    // Let the identity call run as far as it can while the replacing write is held (in-memory storage: microtasks only).
    // discipline-allow: test-fixed-sleep A zero-delay macrotask lets the in-memory storage microtasks run; it waits for no clock or child.
    await new Promise((resolve) => setTimeout(resolve, 0));
    held.release();
    await replaced;
    expect(await completed).toMatchObject({ phoneKeyRef: "goat.pen.key.new", environmentId: "env-1" });
    expect(await machines.load(nodeId)).toMatchObject({ phoneKeyRef: "goat.pen.key.new", environmentId: "env-1", label: "Mac" });
    expect(targets[0]).toMatchObject({ phoneKeyRef: "goat.pen.key.new" });
  });

  it("removes only the machines stored with a given phone key and keeps the rest listed", async () => {
    const s = gatedStorage();
    const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
    const accountKey = "goat.mobile.cloud.noiseKey.v1";
    await machines.put({ ...machine, nodeId: "bbbbbbbbbbbbbbbbbbbbbbbbbe", phoneKeyRef: accountKey });
    await machines.put(machine);
    await machines.put({ ...machine, nodeId: "cccccccccccccccccccccccccq", phoneKeyRef: accountKey });

    const { removed, restored } = await machines.removeByPhoneKeyRef(accountKey);

    expect(removed.map((m) => m.nodeId).sort()).toEqual(["bbbbbbbbbbbbbbbbbbbbbbbbbe", "cccccccccccccccccccccccccq"]);
    expect(restored).toEqual([]);
    expect((await machines.list()).map((m) => m.nodeId)).toEqual([nodeId]);
    expect(await machines.load("bbbbbbbbbbbbbbbbbbbbbbbbbe")).toBeUndefined();
    expect(await machines.removeByPhoneKeyRef(accountKey)).toEqual({ removed: [], restored: [] });
  });

  it("gives a machine the phone paired itself its own key back when the account that approved it signs out", async () => {
    const s = gatedStorage();
    const targets: Array<{ phoneKeyRef: string }> = [];
    const machines = createPenMachines(s.storage, async (target) => { targets.push(target); }, async (relays) => [...relays]);
    const accountKey = "goat.mobile.cloud.noiseKey.v1";
    // Paired from a QR code with its own key, then approved again through the account.
    await machines.put({ ...machine, environmentId: "env-1", label: "Mac" });
    await machines.putCompletedMachine({ ...machine, phoneKeyRef: accountKey, pairedAt: 2 }, { environmentId: "env-1", label: "Mac" });
    expect(await machines.load(nodeId)).toMatchObject({ phoneKeyRef: accountKey, previousPhoneKeyRef: "goat.pen.key.old" });
    await expect(machines.markRefused(nodeId, 3, accountKey)).resolves.toBe(true);

    const { removed, restored } = await machines.removeByPhoneKeyRef(accountKey);

    expect(removed).toEqual([]);
    expect(restored.map((m) => m.nodeId)).toEqual([nodeId]);
    const back = await machines.load(nodeId);
    expect(back).toMatchObject({ phoneKeyRef: "goat.pen.key.old", environmentId: "env-1", label: "Mac" });
    expect(back).not.toHaveProperty("previousPhoneKeyRef");
    expect(back).not.toHaveProperty("refusedAt");
    expect(targets.at(-1)).toMatchObject({ phoneKeyRef: "goat.pen.key.old" });
  });

  it("tells the offline data when a machine lists this phone again and when it refuses it", async () => {
    const s = gatedStorage();
    const offline = {
      refused: vi.fn(async (_environmentId: string | undefined, _phoneKeyRef: string) => {}),
      admitted: vi.fn(async (_environmentId: string | undefined, _phoneKeyRef: string) => {}),
    };
    const machines = createPenMachines(s.storage, async () => {}, async (relays) => [...relays], offline);
    await machines.put(machine);
    // No environment yet: nothing was ever saved for it.
    await machines.markRefused(nodeId, 5);
    expect(offline.refused).not.toHaveBeenCalled();

    await machines.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" });
    expect(offline.admitted.mock.calls).toEqual([["env-1", "goat.pen.key.old"]]);

    await machines.markRefused(nodeId, 6);
    expect(offline.refused.mock.calls).toEqual([["env-1", "goat.pen.key.old"]]);
    // A refusal naming the key the record holds counts.
    await expect(machines.markRefused(nodeId, 7, "goat.pen.key.old")).resolves.toBe(true);
    expect(offline.refused).toHaveBeenCalledTimes(2);

    // Editing routes registers the machine again but is no answer from it.
    await machines.setManualDirect(nodeId, []);
    expect(offline.admitted).toHaveBeenCalledTimes(1);

    const other = "bbbbbbbbbbbbbbbbbbbbbbbbba";
    await machines.putCompletedMachine(
      { ...machine, nodeId: other, phoneKeyRef: "goat.pen.key.studio" },
      { environmentId: "env-2", label: "Studio" },
    );
    expect(offline.admitted.mock.calls).toEqual([
      ["env-1", "goat.pen.key.old"],
      ["env-2", "goat.pen.key.studio"],
    ]);
  });

  it("discards a late answer about a key a re-pairing replaced", async () => {
    const s = gatedStorage();
    const offline = {
      refused: vi.fn(async (_environmentId: string | undefined, _phoneKeyRef: string) => {}),
      admitted: vi.fn(async (_environmentId: string | undefined, _phoneKeyRef: string) => {}),
    };
    const machines = createPenMachines(s.storage, async () => {}, async (relays) => [...relays], offline);
    // Re-paired: the record holds key B and B was already refused; identity reads dialled with A are still out.
    await machines.put({ ...machine, phoneKeyRef: "goat.pen.key.b" });
    await machines.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" }, "goat.pen.key.b");
    await expect(machines.markRefused(nodeId, 10, "goat.pen.key.b")).resolves.toBe(true);
    offline.admitted.mockClear();
    offline.refused.mockClear();
    const before = await machines.load(nodeId);

    // A's late success never lifts B's refusal, and changes nothing on the record.
    await expect(
      machines.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Old name" }, "goat.pen.key.a"),
    ).rejects.toBeInstanceOf(StalePenMachineAnswerError);
    // A's late refusal never marks B refused again or wipes anything.
    await expect(machines.markRefused(nodeId, 11, "goat.pen.key.a")).resolves.toBe(false);

    expect(offline.admitted).not.toHaveBeenCalled();
    expect(offline.refused).not.toHaveBeenCalled();
    expect(await machines.load(nodeId)).toEqual(before);
  });

  it("never marks a machine refused through a key it no longer holds", async () => {
    const s = gatedStorage();
    const offline = { refused: vi.fn(async () => {}), admitted: vi.fn(async () => {}) };
    const machines = createPenMachines(s.storage, async () => {}, async (relays) => [...relays], offline);
    await machines.put({ ...machine, phoneKeyRef: "goat.pen.key.b" });
    await expect(machines.markRefused(nodeId, 12, "goat.pen.key.a")).resolves.toBe(false);
    expect((await machines.load(nodeId))?.refusedAt).toBeUndefined();
  });
});

describe("Pen machines on sign-out: the account machines' direct addresses", () => {
  const accountKey = "goat.mobile.cloud.noiseKey.v1";
  const otherAccountKey = "goat.mobile.cloud.noiseKey.v2";
  const ownKey = "goat.pen.key.own";
  const nodeB = "bbbbbbbbbbbbbbbbbbbbbbbbbe";
  const nodeC = "cccccccccccccccccccccccccq";

  it("forgets them inside the queued step, so a re-pair of the same node keeps what it learns", async () => {
    const s = gatedStorage();
    const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
    await machines.put({ ...machine, phoneKeyRef: accountKey });
    await machines.put({ ...machine, nodeId: nodeB, phoneKeyRef: ownKey });
    const hints = new Map([[nodeId, "account era"], [nodeB, "unrelated"]]);
    const log: string[] = [];
    let release!: () => void;
    const held = new Promise<void>((resolve) => { release = resolve; });
    const forget = vi.fn(async (ids: readonly string[], _storedBeforeMs: number) => {
      await held;
      for (const id of ids) hints.delete(id);
      log.push(`forget ${ids.join(",")}`);
    });

    const removal = machines.removeByPhoneKeyRef(accountKey, forget);
    // discipline-allow: test-fixed-sleep A zero-delay macrotask lets the in-memory storage microtasks run; it waits for no clock or child.
    await Promise.race([removal, new Promise((resolve) => setTimeout(resolve, 0))]);
    expect(forget).toHaveBeenCalledWith([nodeId], expect.any(Number));
    // The person pairs the same machine again while the forget runs; the pairing learns addresses once it is stored.
    const repair = machines.put({ ...machine, phoneKeyRef: "goat.pen.key.new" }).then(() => {
      log.push("re-pair");
      hints.set(nodeId, "new pairing");
    });
    // discipline-allow: test-fixed-sleep A zero-delay macrotask lets the in-memory storage microtasks run; it waits for no clock or child.
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(log).toEqual([]);
    release();
    await Promise.all([removal, repair]);

    expect(log).toEqual([`forget ${nodeId}`, "re-pair"]);
    expect(hints.get(nodeId)).toBe("new pairing");
    expect(hints.get(nodeB)).toBe("unrelated");
    expect(await machines.load(nodeId)).toMatchObject({ phoneKeyRef: "goat.pen.key.new" });
    expect(await removal).toMatchObject({ hintsForgotten: true });
  });

  it("covers restored machines and touches no other account's or self-paired machine (account change)", async () => {
    const s = gatedStorage();
    const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
    await machines.put({ ...machine, phoneKeyRef: accountKey });
    await machines.put({ ...machine, nodeId: nodeB, phoneKeyRef: otherAccountKey });
    // Paired with its own key first, then approved through the account: signing out gives its own key back.
    await machines.put({ ...machine, nodeId: nodeC, phoneKeyRef: ownKey, environmentId: "env-c", label: "Mini" });
    await machines.putCompletedMachine({ ...machine, nodeId: nodeC, phoneKeyRef: accountKey, pairedAt: 2 }, { environmentId: "env-c", label: "Mini" });
    const forget = vi.fn(async (_ids: readonly string[], _storedBeforeMs: number) => undefined);

    const first = await machines.removeByPhoneKeyRef(accountKey, forget);
    expect(forget.mock.calls.map(([ids]) => ids)).toEqual([[nodeId, nodeC]]);
    expect(first.removed.map((m) => m.nodeId)).toEqual([nodeId]);
    expect(first.restored.map((m) => m.nodeId)).toEqual([nodeC]);

    const second = await machines.removeByPhoneKeyRef(otherAccountKey, forget);
    expect(forget.mock.calls[1]?.[0]).toEqual([nodeB]);
    expect(second.removed.map((m) => m.nodeId)).toEqual([nodeB]);
    expect(await machines.load(nodeC)).toMatchObject({ phoneKeyRef: ownKey });
  });

  it("lets the records go and reports it when the forget fails", async () => {
    const s = gatedStorage();
    const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
    await machines.put({ ...machine, phoneKeyRef: accountKey });
    const outcome = await machines.removeByPhoneKeyRef(accountKey, async () => { throw new Error("native down"); });
    expect(outcome).toMatchObject({ hintsForgotten: false });
    expect(outcome.removed.map((m) => m.nodeId)).toEqual([nodeId]);
    expect(await machines.load(nodeId)).toBeUndefined();
  });

  it("holds the write queue no longer than its bound when the forget hangs", async () => {
    vi.useFakeTimers();
    try {
      const s = gatedStorage();
      const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
      await machines.put({ ...machine, phoneKeyRef: accountKey });
      const removal = machines.removeByPhoneKeyRef(accountKey, () => new Promise<void>(() => undefined));
      const later = machines.put({ ...machine, nodeId: nodeB, phoneKeyRef: ownKey });
      await vi.advanceTimersByTimeAsync(FORGET_DIRECT_ADDRS_WAIT_MS);
      expect(await removal).toMatchObject({ hintsForgotten: false });
      await later;
      expect(await machines.load(nodeB)).toMatchObject({ phoneKeyRef: ownKey });
    } finally {
      vi.useRealTimers();
    }
  });

  it("passes the queued step's start, so a forget that completes after the bound leaves a later pairing's hints", async () => {
    vi.useFakeTimers({ now: 1_000_000 });
    try {
      const s = gatedStorage();
      const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
      await machines.put({ ...machine, phoneKeyRef: accountKey });
      // Hints with the time they were learned; the native forget drops only those learned up to its fence.
      const hints = new Map<string, number>([[nodeId, Date.now()]]);
      let finish!: () => void;
      const late = new Promise<void>((resolve) => { finish = resolve; });
      const accountEra = hints.get(nodeId) ?? 0;
      let fence: unknown;
      const removal = machines.removeByPhoneKeyRef(accountKey, async (ids, storedBeforeMs) => {
        fence = storedBeforeMs;
        await late;
        for (const id of ids) if ((hints.get(id) ?? Infinity) <= storedBeforeMs) hints.delete(id);
      });
      await vi.advanceTimersByTimeAsync(FORGET_DIRECT_ADDRS_WAIT_MS);
      expect(await removal).toMatchObject({ hintsForgotten: false });
      await machines.put({ ...machine, phoneKeyRef: "goat.pen.key.new" });
      await vi.advanceTimersByTimeAsync(1000);
      hints.set(nodeId, Date.now()); // the new pairing learns
      finish();
      await vi.advanceTimersByTimeAsync(0);
      // The fence is the queued step's start: it covers the account era and not the new pairing.
      expect(typeof fence).toBe("number");
      expect(fence as number).toBeGreaterThanOrEqual(accountEra);
      expect(fence as number).toBeLessThan(hints.get(nodeId) ?? 0);
      expect(hints.has(nodeId)).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("takes the cutoff after reading the records, right before the forget", async () => {
    vi.useFakeTimers({ now: 5_000_000 });
    try {
      const s = gatedStorage();
      const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
      await machines.put({ ...machine, phoneKeyRef: accountKey });
      await machines.put({ ...machine, nodeId: nodeB, phoneKeyRef: accountKey });
      // Every storage read takes 50 ms of wall time.
      const read = s.storage.getItem;
      let lastReadAt = 0;
      let forgetting = false;
      s.storage.getItem = async (key: string) => {
        vi.setSystemTime(Date.now() + 50);
        const value = await read(key);
        if (!forgetting) lastReadAt = Date.now();
        return value;
      };
      let fence = 0;
      await machines.removeByPhoneKeyRef(accountKey, async (_ids, storedBeforeMs) => {
        forgetting = true;
        fence = storedBeforeMs;
      });
      expect(lastReadAt).toBeGreaterThan(5_000_000);
      expect(fence).toBeGreaterThanOrEqual(lastReadAt);
    } finally {
      vi.useRealTimers();
    }
  });
});

