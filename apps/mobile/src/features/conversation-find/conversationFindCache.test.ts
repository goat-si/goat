import { expect, it } from "vite-plus/test";
import { plainCache, plainFindText } from "./conversationFindMatches";

it("retains recently used search text while bounding entries and total text", () => {
  plainCache.clear();
  for (let i = 0; i < 2000; i++) plainFindText(`**message ${i}**`);
  expect(plainFindText("**message 0**")).toBe("message 0");
  plainFindText("**new**");
  expect(plainCache.size).toBe(2000);
  expect(plainCache.get("**message 0**")).toBe("message 0");
  expect(plainCache.get("**message 1**")).toBeUndefined();
  const huge = "x".repeat(5 * 1024 * 1024);
  expect(plainFindText(huge)).toBe(huge);
  expect(plainCache.get(huge)).toBeUndefined();
});
