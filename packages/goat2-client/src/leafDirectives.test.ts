// Shared golden vectors with crates/goat2-contracts: tests/fixtures/leaf-directives.json runs here and in
// crates/goat2-contracts/src/leaf_directives.rs.
import { describe, expect, it } from "vitest";
import { stripLeafDirectives } from "./leafDirectives.ts";
import { openSharedGolden } from "./testing/sharedGolden.test-utils.ts";

type Vector = readonly [text: string, shown: string];

const { value: vectors } = await openSharedGolden<{ readonly settled: readonly Vector[]; readonly streaming: readonly Vector[] }>(
  "../goat2-contracts/tests/fixtures/leaf-directives.json",
);

describe("stripLeafDirectives (shared Rust/TypeScript vectors)", () => {
  it.each(vectors.settled)("settled %j", (text, shown) => {
    expect(stripLeafDirectives(text)).toBe(shown);
  });

  it.each(vectors.streaming)("streaming %j", (text, shown) => {
    expect(stripLeafDirectives(text, true)).toBe(shown);
  });
});
