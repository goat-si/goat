import { expect, it } from "vite-plus/test";
import { nativeDisplayMarkdown } from "./nativeDisplayMarkdown";
import { nativeDollarTextMarkdown, nativeMathMarkdown } from "./nativeMathMarkdown";

const reply = [
  "**확률 $p$**로 역산해서 $e^{0.711}$배",
  "- 목록 **값 $x$**은\n\n  이어지는 **$y$**도",
  "```ts\nconst a = \"$x$\";\n\n**$p$**로\n```",
  "$$\n\\frac{1}{2}\n$$",
  "> **확률 $p$**로 끝 $5",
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
