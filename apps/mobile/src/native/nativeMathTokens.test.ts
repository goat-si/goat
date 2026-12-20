import { describe, expect, it } from "vite-plus/test";
import { matchShapes, seededTextCases } from "../lib/linearRegexTestSupport";
import { scanNativeMathTokens } from "./nativeMathTokens";

const ORIGINAL = /^[ \t]*(?:>[ \t]*|(?:[-+*]|\d{1,9}[.)])[ \t]+)*(`{3,}|~{3,})([^\n]*)|^(?: {4}|\t)[^\n]*|\n[ \t]*\n|<[^\s<>`]+[:@][^\s<>`]*>|(?:https?:\/\/|www\.)[^\s<>`]+|\]\((?:\\.|[^()\\\n]|\([^()\\\n]*\))*\)|`+|\\.|\$+/gim;

describe("linear native math tokenizer", () => {
  it("preserves every token, offset and fence capture on fixed and seeded inputs", () => {
    const fixed = [
      "", "plain text", "```js\n$x$\n```", "> - ~~~info\n$x$\n> ~~~",
      "1. ```\r\nx\r\n```", "123456789. ```", "1234567890. ```", "    indented $x$",
      "\tindented", "\n\n", "\n \t\n", "\r\n\r\n", "\r$x$", "\u2028$x$", "\u2029$x$",
      "<https://example.com/a> <a@b> <a:b@c> <:> <a> <a b>",
      "http://example.com/$x HTTPS://EXAMPLE.COM/x www.example.com/$x",
      "http://ſ example.com httpſ://x", "](target) [](x) ](a(b)c) ](a\\)b) ]()",
      "](unclosed ](ok) ](bad\n) ](bad\\\n) ](nested (one) end)", "](a(b)c](x)",
      "` `` ``` $ $$ $$$ \\x \\( \\)", "\r\n```\r\n$$x$$\r\n```",
      "한글 $x$ 💡 \\$10 <한글@example>",
    ];
    const seeded = seededTextCases(0x6a74a11, "`~$[]()\\<>@:/.-+*0123456789httpswwwabcABC _\t\r\n한", 700, 90);
    for (const text of [...fixed, ...seeded]) {
      expect(matchShapes(scanNativeMathTokens(text)), JSON.stringify(text)).toEqual(
        matchShapes(text.matchAll(ORIGINAL)),
      );
    }
  });

  it("bounds token scans on 65,000-character hostile inputs", () => {
    for (const text of [
      "](".repeat(32_500),
      "<a".repeat(32_500),
      "`".repeat(65_000),
      "\n ".repeat(32_500),
      "1. ".repeat(21_667),
    ]) {
      const meter = { steps: 0 };
      scanNativeMathTokens(text, meter);
      expect(meter.steps).toBeLessThanOrEqual(10 * text.length + 16);
    }
  });
});
