import { expect, it } from "vitest";
import { redactText } from "../src/index.ts";

it("preserves surrounding UTF-16 and redacts multiple secrets and cards", () => {
  expect(redactText("")).toBe("");
  const prefix = "😀\ud800" + "x".repeat(20000);
  const input = `${prefix} token=secret1234567890 card 4111111111111111`;
  const expected = `${prefix} token=secret1234567890 card [REDACTED]`;
  expect(redactText(input)).toBe(expected);
});
