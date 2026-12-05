import { expect, it } from "vitest";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { publishCardRevision } from "../host/cardRevisions.ts";
import type { ThreadCard } from "../host/wire.ts";
import { createPendingRemoteReads, pendingRemoteReads, RemoteReadSync } from "./remoteReadSync.ts";

const card = (key: string, remote: boolean, unread: boolean) => ({
  id: key, unread, machine: remote ? { nodeId: key.endsWith("0") ? "a" : "b", name: "host" } : null,
}) as ThreadCard;

it("keeps object order for membership changes, forks, numeric keys and reinsertion", () => {
  const positions = Object.fromEntries(["2", "10", "a", "b"].map((key) => [key, { seq: 1 }]));
  const project = createPendingRemoteReads(positions);
  const sync = new RemoteReadSync();
  const first = { a: card("a", false, true), "10": card("10", true, true), b: card("b", true, true), "2": card("2", true, true) };
  expect(project(first, sync, 0).map((p) => p.key)).toEqual(["2", "10", "b"]);
  const second = { ...first, a: card("a", true, true), "10": card("10", false, true) };
  publishCardRevision(first, second, new Set(["a", "10"]));
  expect(project(second, sync, 0).map((p) => p.key)).toEqual(["2", "a", "b"]);
  const fork = { ...first, b: card("b", false, true) };
  publishCardRevision(first, fork, new Set(["b"]));
  expect(project(fork, sync, 0).map((p) => p.key)).toEqual(["2", "10"]);
  const reinserted = { ...second } as Record<string, ThreadCard>;
  delete reinserted.a;
  reinserted.a = card("a", true, true);
  publishCardRevision(second, reinserted, null);
  expect(project(reinserted, sync, 0).map((p) => p.key)).toEqual(["2", "b", "a"]);
});

it("matches the full scan across replacements, skipped histories, structural edits and transient sync state", () => {
  let seed = 17;
  const rand = (n: number) => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return Math.floor(seed / 0x100000000 * n); };
  const positions: Record<string, { seq: number }> = {};
  let cards: Record<string, ThreadCard> = {};
  for (let i = 0; i < 40; i++) { const key = `k${i}`; cards[key] = card(key, i % 2 === 0, true); positions[key] = { seq: 3 }; }
  const project = createPendingRemoteReads(positions);
  let sync = new RemoteReadSync();
  let now = 0;
  let nonemptyChecks = 0;
  for (let step = 0; step < 1200; step++) {
    if (step % 40 === 0) sync = new RemoteReadSync();
    now += rand(7000);
    const before = cards;
    const changes = new Set<string>();
    cards = { ...cards };
    for (let i = 0; i < 3; i++) {
      const key = `k${rand(40)}`;
      changes.add(key);
      cards[key] = card(key, rand(2) === 0, rand(3) !== 0);
      positions[key] = { seq: rand(15) };
    }
    if (step % 23 === 0) {
      const key = `k${rand(40)}`;
      delete cards[key];
      cards[key] = card(key, true, true);
      publishCardRevision(before, cards, null);
    } else if (step % 19 === 0) {
      const intermediate = { ...cards };
      publishCardRevision(before, intermediate, changes);
      publishCardRevision(intermediate, cards, changes);
    } else if (step % 17 !== 0) publishCardRevision(before, cards, changes);
    if (step % 29 === 0) {
      cards.k0 = card("k0", true, false);
      publishCardRevision(cards, cards, new Set(["k0"]));
    }
    const key = `k${rand(40)}`;
    const machine = { nodeId: key.endsWith("0") ? "a" : "b", name: "host" };
    switch (rand(5)) {
      case 0: sync.begin(key); break;
      case 1: sync.synced(key, machine.nodeId, rand(15)); break;
      case 2: sync.failed(key, machine, "pending", now, rand(15)); break;
      case 3: sync.failed(key, machine, "failed", now, rand(15)); break;
      case 4: sync.failed(key, machine, "local_only", now, rand(15)); break;
    }
    expect(project(cards, sync, now)).toEqual(pendingRemoteReads(cards, positions, sync, now));
    // Check ordering with capacity available even when the simulated sends above fill every slot.
    const ready = new RemoteReadSync();
    const expected = pendingRemoteReads(cards, positions, ready, now);
    expect(project(cards, ready, now)).toEqual(expected);
    if (expected.length > 0) nonemptyChecks++;
  }
  expect(nonemptyChecks).toBeGreaterThan(1000);
});

it("releases old maps and releases the final map when its consumer is dropped", async () => {
  setFlagsFromString("--expose_gc");
  const gc = runInNewContext("gc") as () => void;
  function setup() {
    let project: ReturnType<typeof createPendingRemoteReads> | undefined = createPendingRemoteReads({ a: { seq: 1 } });
    const sync = new RemoteReadSync();
    let cards = { a: card("a", true, true) };
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 20; i++) {
      const next = { a: card(`a${i}`, true, true) };
      publishCardRevision(cards, next, new Set(["a"]));
      project(next, sync, 0);
      refs.push(new WeakRef(next));
      cards = next;
    }
    return { refs, drop: () => { project = undefined; } };
  }
  const { refs, drop } = setup();
  for (let i = 0; i < 4; i++) { await new Promise<void>((resolve) => setTimeout(resolve, 0)); gc(); }
  expect(refs.slice(0, -1).filter((ref) => ref.deref())).toHaveLength(0);
  drop();
  for (let i = 0; i < 4; i++) { await new Promise<void>((resolve) => setTimeout(resolve, 0)); gc(); }
  expect(refs.at(-1)?.deref()).toBeUndefined();
});
