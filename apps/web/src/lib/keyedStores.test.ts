// A store is asked for during a render and subscribed to after it; in between, other keys can push it out.
import { describe, expect, it } from "vitest";
import { createKeyedStores, type KeyedStore } from "./keyedStores.ts";

class Store implements KeyedStore {
  readers = 0;
  released = 0;
  private readonly onUsed: () => void;
  constructor(onUsed: () => void) { this.onUsed = onUsed; }
  isIdle() { return this.readers === 0; }
  release() { this.released += 1; }
  read() { this.readers += 1; this.onUsed(); }
}

const owner = {};
const twoIdle = () => createKeyedStores((_owner: object, _key: string, onUsed) => new Store(onUsed), 2);

describe("a store pushed out before its first reader", () => {
  it("is the store of its key again once somebody reads it, and stays", () => {
    const stores = twoIdle();
    const first = stores.get(owner, "a");
    stores.get(owner, "b");
    stores.get(owner, "c");
    expect(stores.peek(owner, "a")).toBeUndefined();
    expect(first.released).toBe(1);
    first.read();
    expect(stores.get(owner, "a")).toBe(first);
    for (const key of ["d", "e", "f"]) stores.get(owner, key);
    expect(stores.peek(owner, "a")).toBe(first);
  });

  it("does not replace a newer store of its key", () => {
    const stores = twoIdle();
    const first = stores.get(owner, "a");
    stores.get(owner, "b");
    stores.get(owner, "c");
    const newer = stores.get(owner, "a");
    expect(newer).not.toBe(first);
    first.read();
    expect(stores.get(owner, "a")).toBe(newer);
  });
});

it("drops the idle store used longest ago first", () => {
  const stores = twoIdle();
  stores.get(owner, "a");
  stores.get(owner, "b");
  stores.get(owner, "a");
  stores.get(owner, "c");
  expect(stores.peek(owner, "b")).toBeUndefined();
  expect(stores.peek(owner, "a")).toBeDefined();
});
