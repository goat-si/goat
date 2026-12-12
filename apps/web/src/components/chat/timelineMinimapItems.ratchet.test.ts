import { expect, it } from "vitest";
import { resolveTimelineMinimapPreview } from "./timelineMinimapItems";

it("keeps Unicode and clips a long user preview at UTF-16 boundaries", () => {
  const item = { id: "a", rowIndex: 0, userText: "", assistantText: null };
  expect(resolveTimelineMinimapPreview(item)?.userText).toBeNull();
  expect(resolveTimelineMinimapPreview({ ...item, userText: "a".repeat(1499) + "😀tail" })?.userText).toBe("a".repeat(1499));
  expect(resolveTimelineMinimapPreview({ ...item, userText: "hello [file](t3-context://v1/file/ctx_1) end" })?.userText).toBe("hello file end");
  expect(resolveTimelineMinimapPreview({ ...item, userText: "😀\ud800 text" })?.userText).toBe("😀\ud800 text");
});
