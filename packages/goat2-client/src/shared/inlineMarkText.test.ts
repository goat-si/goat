import { describe, expect, it } from "vitest";
import { goatBotPreviewText } from "./goatBotPreviewText.ts";
import { stripInlineMarks } from "./inlineMarkText.ts";

describe("stripInlineMarks", () => {
  it.each([
    ["A :mark[key]{rank=1 tone=good} point", "A key point"],
    [":mark[a [b] :mark[c]{rank=1}]: d", "a [b] c: d"],
    ["Cut :mark[in the mid", "Cut in the mid"],
    ["Cut :mark[in]{ran", "Cut in"],
    ["`:mark[a]` :mark[b]", "`:mark[a]` b"],
    ["\\:mark[a]", "\\:mark[a]"],
    ["Plain [text](url) at 10:30", "Plain [text](url) at 10:30"],
  ])("%j", (text, expected) => {
    expect(stripInlineMarks(text)).toBe(expected);
  });

  it("keeps marks out of card previews", () => {
    expect(goatBotPreviewText("**Done.** :mark[Tests pass]{rank=1 tone=good}, see [log](x)")).toBe("Done. Tests pass, see log");
  });
});
