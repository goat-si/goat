import { describe, expect, it } from "vitest";

import { goatBotPreviewText } from "./goatBotPreviewText.ts";

describe("goatBotPreviewText reads a message as one plain line", () => {
  it.each([
    ["## Status\n\n**Done.** The *flaky* test passes.", "Status Done. The flaky test passes."],
    ["- first\n- second\n1. third\n- [x] fourth", "first second third fourth"],
    ["See [PR #42](https://github.com/a/b/pull/42) and ![shot](a.png)", "See PR #42 and shot"],
    ["Run `vp test` then:\n```sh\nvp run dev\n```", "Run vp test then: vp run dev"],
    ["> quoted ~~old~~ new\n\n---\n\nafter", "quoted old new after"],
    ["| File | State |\n| --- | --- |\n| a.ts | ok |", "File State a.ts ok"],
    [
      "Keep snake_case_names and 2 * 3 = 6 and \\*stars\\*",
      "Keep snake_case_names and 2 * 3 = 6 and *stars*",
    ],
    ["Visit <https://goat.si> __now__", "Visit https://goat.si now"],
  ])("%j", (markdown, plain) => {
    expect(goatBotPreviewText(markdown)).toBe(plain);
  });
});

describe("bounded card previews", () => {
  it.each([
    ["**`20261215.1` 머지**했습니다: - **PR #6063** (모바일 `아이린` 봇 ...", "20261215.1 머지했습니다: PR #6063 (모바일 아이린 봇 ..."],
    ["> ## 확인\r\n- [X] __merged__  *now*\n1. _ok_ ~~old~~", "확인 merged now ok old"],
    ["goat_thread_send user__id _private $10 2*3 a - b 1.5 #42", "goat_thread_send user__id _private $10 2*3 a - b 1.5 #42"],
    ["`foo_bar`\n```ts\nlet x = a * b;\n```\n끝", "foo_bar let x = a * b; 끝"],
    ["[**docs**](https://a/b_(1)) ![alt](img.png) [PR](https://clipped", "docs alt PR"],
    ["check || stop, build | tee log, 2 ** 3, __dirname, user__id", "check || stop, build | tee log, 2 ** 3, __dirname, user__id"],
    ["결과:**완료**", "결과:완료"],
    ["|| stop and **/*.ts", "|| stop and **/*.ts"],
    ["__filename and __bold__ with ~~deleted~~", "__filename and bold with deleted"],
    ["2 ** 3, 2 * 3, 2*3, $10 and (*emphasis*)", "2 ** 3, 2 * 3, 2*3, $10 and (emphasis)"],
    ["a ![](plot.png) [arr[0]](https://docs/a_(b))", "a arr[0]"],
    ["**streaming `partial", "streaming partial"],
    ["[ordinary] text and (parentheses)", "[ordinary] text and (parentheses)"],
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
