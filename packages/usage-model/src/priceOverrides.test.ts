import { describe, expect, it } from "vitest";
import {
  isSafeOverrideKey,
  parsePriceOverrides,
  sanitizePriceOverrides,
} from "./priceOverrides.ts";

describe("priceOverrides", () => {
  it("validates safe override keys", () => {
    expect(isSafeOverrideKey("gpt-6.1-sol")).toBe(true);
    expect(isSafeOverrideKey("  claude-opus-5-5  ")).toBe(true);
    expect(isSafeOverrideKey("")).toBe(false);
    expect(isSafeOverrideKey("   ")).toBe(false);
    expect(isSafeOverrideKey("__proto__")).toBe(false);
    expect(isSafeOverrideKey(" __proto__ ")).toBe(false);
    expect(isSafeOverrideKey("constructor")).toBe(false);
    expect(isSafeOverrideKey("prototype")).toBe(false);
  });

  it("parses valid JSON strings and plain objects", () => {
    const json = JSON.stringify({
      " gpt-6.1-sol ": {
        inputCostPerMillionTokens: 2.5,
        outputCostPerMillionTokens: 10,
        cacheReadCostPerMillionTokens: 0.25,
        cacheWriteCostPerMillionTokens: 3.125,
      },
      "free-model": {
        inputCostPerMillionTokens: 0,
        outputCostPerMillionTokens: 0,
      },
    });

    const fromJson = parsePriceOverrides(json);
    expect(fromJson).toEqual({
      "gpt-6.1-sol": {
        inputCostPerMillionTokens: 2.5,
        outputCostPerMillionTokens: 10,
        cacheReadCostPerMillionTokens: 0.25,
        cacheWriteCostPerMillionTokens: 3.125,
      },
      "free-model": {
        inputCostPerMillionTokens: 0,
        outputCostPerMillionTokens: 0,
      },
    });

    const fromObj = parsePriceOverrides({
      "claude-sonnet": {
        inputCostPerMillionTokens: 3,
        outputCostPerMillionTokens: 15,
      },
    });
    expect(fromObj).toEqual({
      "claude-sonnet": {
        inputCostPerMillionTokens: 3,
        outputCostPerMillionTokens: 15,
      },
    });
  });

  it("rejects invalid JSON, primitives, arrays, and empty inputs", () => {
    expect(parsePriceOverrides("")).toEqual({});
    expect(parsePriceOverrides("   ")).toEqual({});
    expect(parsePriceOverrides("{invalid-json")).toEqual({});
    expect(parsePriceOverrides("null")).toEqual({});
    expect(parsePriceOverrides("123")).toEqual({});
    expect(parsePriceOverrides('"string"')).toEqual({});
    expect(parsePriceOverrides("[]")).toEqual({});
    expect(parsePriceOverrides(null)).toEqual({});
    expect(parsePriceOverrides(undefined)).toEqual({});
    expect(parsePriceOverrides(42)).toEqual({});
    expect(parsePriceOverrides(true)).toEqual({});
    expect(parsePriceOverrides(["a", "b"])).toEqual({});
  });

  it("blocks __proto__, constructor, and prototype pollution without mutating Object.prototype", () => {
    const maliciousJson =
      '{"__proto__":{"polluted":true,"inputCostPerMillionTokens":1,"outputCostPerMillionTokens":2},"constructor":{"inputCostPerMillionTokens":1,"outputCostPerMillionTokens":2},"prototype":{"inputCostPerMillionTokens":1,"outputCostPerMillionTokens":2},"safe-model":{"inputCostPerMillionTokens":4,"outputCostPerMillionTokens":12}}';

    const result = parsePriceOverrides(maliciousJson);
    expect(Object.prototype).not.toHaveProperty("polluted");
    expect(Object.hasOwn(result, "__proto__")).toBe(false);
    expect(Object.hasOwn(result, "constructor")).toBe(false);
    expect(Object.hasOwn(result, "prototype")).toBe(false);
    expect(result["safe-model"]).toEqual({
      inputCostPerMillionTokens: 4,
      outputCostPerMillionTokens: 12,
    });
  });

  it("rejects empty keys and negative, NaN, Infinity, or non-numeric rates", () => {
    const result = parsePriceOverrides({
      "": { inputCostPerMillionTokens: 1, outputCostPerMillionTokens: 2 },
      "   ": { inputCostPerMillionTokens: 1, outputCostPerMillionTokens: 2 },
      "neg-in": { inputCostPerMillionTokens: -1, outputCostPerMillionTokens: 2 },
      "neg-out": { inputCostPerMillionTokens: 1, outputCostPerMillionTokens: -0.01 },
      "nan-in": { inputCostPerMillionTokens: Number.NaN, outputCostPerMillionTokens: 2 },
      "inf-out": {
        inputCostPerMillionTokens: 1,
        outputCostPerMillionTokens: Number.POSITIVE_INFINITY,
      },
      "neg-cache-read": {
        inputCostPerMillionTokens: 1,
        outputCostPerMillionTokens: 2,
        cacheReadCostPerMillionTokens: -0.5,
      },
      "nan-cache-write": {
        inputCostPerMillionTokens: 1,
        outputCostPerMillionTokens: 2,
        cacheWriteCostPerMillionTokens: Number.NaN,
      },
      "not-object": "bad",
      "array-val": [1, 2],
      "valid-model": {
        inputCostPerMillionTokens: 5,
        outputCostPerMillionTokens: 15,
        cacheReadCostPerMillionTokens: 0.5,
      },
    });

    expect(Object.keys(result)).toEqual(["valid-model"]);
    expect(result["valid-model"]).toEqual({
      inputCostPerMillionTokens: 5,
      outputCostPerMillionTokens: 15,
      cacheReadCostPerMillionTokens: 0.5,
    });
  });

  it("sanitizes existing override records safely", () => {
    const dirty: Record<string, { inputCostPerMillionTokens: number; outputCostPerMillionTokens: number }> =
      {};
    Object.defineProperty(dirty, "__proto__", {
      value: { inputCostPerMillionTokens: 1, outputCostPerMillionTokens: 2 },
      enumerable: true,
    });
    dirty["  good-model "] = { inputCostPerMillionTokens: 2, outputCostPerMillionTokens: 8 };
    dirty["bad-rate"] = { inputCostPerMillionTokens: -5, outputCostPerMillionTokens: 8 };

    const clean = sanitizePriceOverrides(dirty);
    expect(Object.keys(clean)).toEqual(["good-model"]);
    expect(clean["good-model"]).toEqual({
      inputCostPerMillionTokens: 2,
      outputCostPerMillionTokens: 8,
    });
  });
});
