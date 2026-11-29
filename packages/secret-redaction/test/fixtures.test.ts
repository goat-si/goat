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
  it("is idempotent on its own output", () => {
    for (const { output } of fixtures.texts) expect(redactText(output)).toBe(output);
  });
});
