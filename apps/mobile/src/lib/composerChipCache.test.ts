import { expect, it } from "vite-plus/test";
import { readableChipAccents } from "./composerChipPresentation";

it("bounds theme and accent combinations while preserving recently read colors", () => {
  readableChipAccents.clear();
  for (let i = 0; i < 256; i++) readableChipAccents.set(`theme-${i}`, `color-${i}`);
  expect(readableChipAccents.get("theme-0")).toBe("color-0");
  readableChipAccents.set("next", "color-next");
  expect(readableChipAccents.size).toBe(256);
  expect(readableChipAccents.get("theme-0")).toBe("color-0");
  expect(readableChipAccents.get("theme-1")).toBeUndefined();
});
