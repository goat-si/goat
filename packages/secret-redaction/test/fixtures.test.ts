import { describe, expect, it } from "vitest";
import fixtures from "../fixtures.json" with { type: "json" };
import { isSensitiveField, redactText } from "../src/index.ts";

// The same fixtures run through the Rust engine (crates/goat2-host secrets::redact).
describe("shared redaction fixtures", () => {
  it.each(fixtures.fields)("field %#", ({ field, sensitive }) => {
    expect(isSensitiveField(field)).toBe(sensitive);
  });
  it.each(fixtures.texts)("text %#", ({ input, output }) => {
    expect(redactText(input)).toBe(output);
  });
  // Review r3: every rule runs in linear time on adversarial input (a name class that matched
  // its own start character made the query rule quadratic: 60,000 "?" took 3.2 s).
  it.each([
    ["?", 200_000],
    ["&", 200_000],
    ['"', 200_000],
    ['"a":', 50_000],
    ["\n ", 100_000],
    [" eyJaaaaa.", 20_000],
    [" Bearer ", 20_000],
    ["4111 ", 50_000],
    ["%41", 50_000],
  ] as const)("stays fast on %j repeated %i times", (unit, times) => {
    const input = unit.repeat(times);
    const started = performance.now();
    redactText(input);
    expect(performance.now() - started).toBeLessThan(1_000);
  });
  it("is idempotent on its own output", () => {
    for (const { output } of fixtures.texts) expect(redactText(output)).toBe(output);
  });
});
