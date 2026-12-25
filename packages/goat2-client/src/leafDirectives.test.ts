import { describe, expect, it } from "vitest";
import vectors from "../../../crates/goat2-contracts/tests/fixtures/leaf-directives.json";
import { stripLeafDirectives } from "./leafDirectives.ts";

describe("stripLeafDirectives (shared Rust/TypeScript vectors)", () => {
  it.each(vectors.settled)("settled %j", (text, shown) => {
    expect(stripLeafDirectives(text!)).toBe(shown);
  });

  it.each(vectors.streaming)("streaming %j", (text, shown) => {
    expect(stripLeafDirectives(text!, true)).toBe(shown);
  });
});
