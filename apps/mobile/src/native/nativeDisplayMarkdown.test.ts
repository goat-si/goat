import { expect, it } from "vite-plus/test";
import { nativeDisplayMarkdown } from "./nativeDisplayMarkdown";
import { nativeDollarTextMarkdown, nativeMathMarkdown } from "./nativeMathMarkdown";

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
    const whole = math ? nativeMathMarkdown : nativeDollarTextMarkdown;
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
    const whole = math ? nativeMathMarkdown : nativeDollarTextMarkdown;
    nativeDisplayMarkdown("1. 가격 $5\n\nnew\n", math);
    const list = "1. 가격 $5\n\n    ~~~md\n   __확률 $p$__로\n    ~~~\n\n가격 $5";
    expect(nativeDisplayMarkdown(list, math)).toBe(whole(list));
  }
});
