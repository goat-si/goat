import { expect, it } from "vitest";
import type { TextContent } from "pdfjs-dist/types/src/display/api";
import { pageText } from "./pdfSearch";

it("indexes UTF-16 offsets and line breaks for empty and large pages", () => {
  expect(pageText({ items: [] })).toEqual({ text: "", starts: [] });
  const item = (str: string, hasEOL: boolean) => ({ str, hasEOL, dir: "ltr", width: 0, height: 0, transform: [1, 0, 0, 1, 0, 0], fontName: "x" });
  const items = [item("😀\ud800", true), ...Array.from({ length: 10000 }, () => item("x", false))] as TextContent["items"];
  const result = pageText({ items });
  expect(result.text).toBe("😀\ud800\n" + "x".repeat(10000));
  expect(result.starts.slice(0, 3)).toEqual([0, 4, 5]);
  expect(result.starts.at(-1)).toBe(10003);
});
