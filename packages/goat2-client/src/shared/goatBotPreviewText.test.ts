import { describe, expect, it } from "vitest";

import { goatBotPreviewText } from "./goatBotPreviewText.ts";

describe("bounded card previews", () => {
  it.each([
    ["goat_thread_send user__id _private $10 2*3 a - b 1.5 #42", "goat_thread_send user__id _private $10 2*3 a - b 1.5 #42"],
    ["[**docs**](https://a/b_(1)) ![alt](img.png) [PR](https://clipped", "docs alt PR"],
    ["check || stop, build | tee log, 2 ** 3, __dirname, user__id", "check || stop, build | tee log, 2 ** 3, __dirname, user__id"],
    ["|| stop and **/*.ts", "|| stop and **/*.ts"],
    ["a ![](plot.png) [arr[0]](https://docs/a_(b))", "a arr[0]"],
    ["**streaming `partial", "streaming partial"],
    [
      '이름은 카본인데 <citation refs="VKVvM9weAuqsagapmm6N9">소재는 아라미드이고, AR 필름 2장이 같이 들어 있어</citation>.',
      "이름은 카본인데 소재는 아라미드이고, AR 필름 2장이 같이 들어 있어.",
    ],
    [
      '필름 가운데에 선이 보여도 바로 떼지 마. <citation refs="z59M_JCArcmBhJuGgJBsV">시간이 지나면 보통 옅어진다</citation>고 삼성이 안내하고 있어.',
      "필름 가운데에 선이 보여도 바로 떼지 마. 시간이 지나면 보통 옅어진다고 삼성이 안내하고 있어.",
    ],
    [
      'Keep `<citation refs="a">code</citation>` and unwrap <antml:cite index="1-2">prose</antml:cite> <citation refs="self"/>',
      'Keep <citation refs="a">code</citation> and unwrap prose',
    ],
    ["x".repeat(511) + "🚀more", "x".repeat(511)],
  ])("formats %s", (input, expected) => {
    expect(goatBotPreviewText(input)).toBe(expected);
  });

  it("formats 1,500 streaming prefixes in a DOM-free process and ignores the unbounded tail", () => {
    expect("document" in globalThis).toBe(false);
    const tail = " ".repeat(512) + "unread".repeat(100);
    const results = Array.from({ length: 1500 }, (_, i) =>
      goatBotPreviewText(`- [x] **완료 ${i}** [task](url) \`goat_thread_send\`${tail}`),
    );
    expect(results).toEqual(Array.from({ length: 1500 }, (_, i) => `완료 ${i} task goat_thread_send`));
  });
});
