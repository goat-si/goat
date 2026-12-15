import { expect, it } from "vite-plus/test";
import { nativeDisplayMarkdown } from "./nativeDisplayMarkdown";
import { nativeMathMarkdown } from "./nativeMathMarkdown";

const unchanged = (text: string) => text;

const reply = [
  "**확률 $p$**로 역산해서 $e^{0.711}$배",
  "- 목록 **값 $x$**은\n\n  이어지는 **$y$**도",
  "```ts\nconst a = \"$x$\";\n\n**$p$**로\n```",
  "$$\n\\frac{1}{2}\n$$",
  "> **확률 $p$**로 끝 $5",
  "인용 `x",
  "나머지` 확률$p$로 [r] **값 $q$**은",
  "[r]: https://example.org",
  "",
].join("\n\n");

it("streams the same display copy as one pass over the whole reply", () => {
  for (const math of [true, false]) {
    const whole = math ? nativeMathMarkdown : unchanged;
    for (let i = 1; i <= reply.length; i++) {
      const prefix = reply.slice(0, i);
      expect(nativeDisplayMarkdown(prefix, math)).toBe(whole(prefix));
    }
  }
});

it("keeps a code span that the scan closes after an escaped backtick", () => {
  const reply = "Use `\\`\n\nEscape `\\` in `echo $HOME`\n\nend\n";
  for (let i = 1; i <= reply.length; i++) {
    const prefix = reply.slice(0, i);
    expect(nativeDisplayMarkdown(prefix, true)).toBe(nativeMathMarkdown(prefix));
  }
  expect(nativeDisplayMarkdown(reply, true)).toContain("`echo $HOME`");
});

it("gives a copy that keeps its own source (notes) formulas only", () => {
  expect(nativeDisplayMarkdown("**확률 $p$**로 확률$p$로", true, true)).toBe("**확률 $p$**로 확률\\(p\\)로");
  expect(nativeDisplayMarkdown("**확률 $p$**로", false, true)).toBe("**확률 $p$**로");
});

it("reuses a settled prefix only when the next line starts a new block", () => {
  for (const math of [true, false]) {
    const whole = math ? nativeMathMarkdown : unchanged;
    nativeDisplayMarkdown("1. 가격 $5\n\nnew\n", math);
    const list = "1. 가격 $5\n\n    ~~~md\n   __확률 $p$__로\n    ~~~\n\n가격 $5";
    expect(nativeDisplayMarkdown(list, math)).toBe(whole(list));
  }
});

it("gives a reply with a table delimiter row the same copy warm and cold", () => {
  const reply = "**확률 $p$**로 | foo\n\na | b\n---|---\nx|y\n\n끝\n";
  nativeDisplayMarkdown(reply.slice(0, reply.indexOf("---")), true);
  expect(nativeDisplayMarkdown(reply, true)).toBe(nativeMathMarkdown(reply));
});

it("checks a delimiter row with a long run of spaces in linear time", () => {
  for (const n of [8_000, 64_000]) {
    const markdown = "**확률 $p$**로\n\n|---" + " ".repeat(n) + "x";
    const started = performance.now();
    nativeDisplayMarkdown(markdown, true);
    expect(performance.now() - started).toBeLessThan(250);
  }
});

it("keeps goat2's copy when unmatched emphasis inside a display would slow the repair", () => {
  for (const n of [2_000, 8_000]) {
    const markdown = "**확률 $p$**로\n$$\n" + "a* ".repeat(n) + "\n$$";
    const started = performance.now();
    const shown = nativeDisplayMarkdown(markdown, true);
    expect(performance.now() - started).toBeLessThan(250);
    expect(shown).toBe(nativeMathMarkdown(markdown, false));
  }
});
