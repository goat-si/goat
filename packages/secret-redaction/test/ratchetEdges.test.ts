import { expect, it } from "vitest";
import { redactText } from "../src/index.ts";

it("keeps the text around a redacted card intact, astral and lone surrogates included", () => {
  expect(redactText("")).toBe("");
  const prefix = "😀\ud800" + "x".repeat(20000);
  const input = `${prefix} token=secret1234567890 card 4111111111111111`;
  const expected = `${prefix} token=secret1234567890 card [REDACTED]`;
  expect(redactText(input)).toBe(expected);
});

it("redacts a card that follows a redacted credential at the card's new offset", () => {
  // A credential rule rewrites the text first; the card found in the original text is moved by that edit.
  expect(redactText("😀 --password=hunter2secret then card 4111111111111111")).toBe("😀 --password=[REDACTED] then card [REDACTED]");
  expect(redactText("--password=4111 1111 1111 1111 and 5555555555554444")).toBe("--password=[REDACTED] and [REDACTED]");
});
