import { expect, it } from "vitest";
import { parseGoatBotQuote } from "./quote.ts";

it("reads the person's words and a quoted source of several lines", () => {
  expect(parseGoatBotQuote("answer\n\n> first\n> second")).toEqual({
    text: "answer",
    quote: "first\nsecond",
  });
});

it("keeps plain text, a typed quote with nothing before it, and a quote mid-message intact", () => {
  expect(parseGoatBotQuote("hello")).toEqual({ text: "hello" });
  expect(parseGoatBotQuote("> my own words")).toEqual({ text: "> my own words" });
  expect(parseGoatBotQuote("> cited\n\nmy point")).toEqual({ text: "> cited\n\nmy point" });
});
