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
    ["A stray \` tick, then :mark[key]{rank=1}", "A stray \` tick, then key"],
    ["~~~\n:mark[a]\n~~~\n:mark[b]", "~~~\n:mark[a]\n~~~\nb"],
    ["\`\`\`md\n:mark[a]\n\n:mark[b]\n\`\`\`\n\n:mark[c]", "\`\`\`md\n:mark[a]\n\n:mark[b]\n\`\`\`\n\nc"],
    ["Text\n\n    :mark[code]\n\n:mark[text]", "Text\n\n    :mark[code]\n\ntext"],
    ["- One\n\n    :mark[in the list]{rank=2}", "- One\n\n    in the list"],
    ["- One\n\n  \`\`\`\n  :mark[code]\n  \`\`\`\n- :mark[two]", "- One\n\n  \`\`\`\n  :mark[code]\n  \`\`\`\n- two"],
    ["\`\`\`a\`\`\` span\n:mark[b]", "\`\`\`a\`\`\` span\nb"],
    ["Over :mark[two\nlines]{rank=1}", "Over two\nlines"],
    ["Plain [text](url) at 10:30", "Plain [text](url) at 10:30"],
  ])("%j", (text, expected) => {
    expect(stripInlineMarks(text)).toBe(expected);
  });

  it("keeps marks out of card previews", () => {
    expect(goatBotPreviewText("**Done.** :mark[Tests pass]{rank=1 tone=good}, see [log](x)")).toBe("Done. Tests pass, see log");
  });
});
