import { describe, expect, it } from "vitest";
import fixtures from "../fixtures.json" with { type: "json" };
import { isSensitiveField, redactDiagnosticText, redactText } from "../src/index.ts";

// The same fixtures run through the Rust engine (crates/goat2-secret-redaction).
describe("shared redaction fixtures", () => {
  it.each(fixtures.fields)("field %#", ({ field, sensitive }) => {
    expect(isSensitiveField(field)).toBe(sensitive);
  });
  it.each(fixtures.texts)("text %#", ({ input, output }) => {
    expect(redactText(input)).toBe(output);
  });
  it("masks every neighboring card despite overlapping candidates and IDs", () => {
    for (const prefix of fixtures.overlapPrefixes) for (const card of fixtures.overlapCards) {
      const output = redactText(`${prefix} ${card}`);
      expect(output.endsWith("[REDACTED]"), `${prefix} ${card}: ${output}`).toBe(true);
    }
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
    ["visa2-4111 1111 1111 1112 ", 10_000],
    ["visa2-4111-1111-1111-1111-0000", 10_000],
    ["ref2-5555-4444-3337 4111 1111 1111 1111 ", 10_000],
    ["--password=4111 1111 1111 1111 ", 10_000],
    ["%41", 50_000],
    [" --a", 50_000],
    ["--a-", 50_000],
    [" --token ", 30_000],
    ["key ", 50_000],
    [" 0123456789abcdef", 20_000],
    ["token:        ", 20_000],
  ] as const)("stays fast on %j repeated %i times", (unit, times) => {
    const input = unit.repeat(times);
    const started = performance.now();
    redactText(input);
    redactDiagnosticText(input);
    expect(performance.now() - started).toBeLessThan(1_000);
  });
  it.each(fixtures.diagnosticTexts)("diagnostic text %#", ({ input, output }) => {
    expect(redactDiagnosticText(input)).toBe(output);
    expect(redactDiagnosticText(output)).toBe(output);
  });
  it("is idempotent on its own output", () => {
    for (const { output } of fixtures.texts) expect(redactText(output)).toBe(output);
  });
});
