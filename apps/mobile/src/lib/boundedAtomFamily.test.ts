import { Atom } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";

import { boundedAtomFamily } from "./boundedAtomFamily";

describe("boundedAtomFamily", () => {
  it("returns the same atom for a recent key and never holds more than its capacity", () => {
    const family = boundedAtomFamily(4, (key: string) => Atom.make(key));
    const first = family("a");
    expect(family("a")).toBe(first);
    for (let index = 0; index < 100; index += 1) family(`k${index}`);
    expect(family.size()).toBe(4);
    expect(family("a")).not.toBe(first);
  });

  it("keeps a key that is used again among the most recent", () => {
    const family = boundedAtomFamily(2, (key: string) => Atom.make(key));
    const a = family("a");
    family("b");
    family("a");
    family("c");
    expect(family("a")).toBe(a);
    expect(family.size()).toBe(2);
  });
});
