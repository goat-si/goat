// Media lengths, elapsed times and recorded pixel sizes read in the reader's language (ledger N7 and N9).
import { describe, expect, it } from "vitest";
import ko from "../i18n/translations/ko/mediaGen.json";
import type { WebTranslationKey } from "../i18n/index.ts";
import { formatMediaResolutionText, parseMediaPixelSize } from "./mediaLabels.ts";

function translator(table: Record<string, string>) {
  return (key: WebTranslationKey, vars: Readonly<Record<string, string | number>> = {}) =>
    (table[key] ?? key).replace(/\{(\w+)\}/g, (_, name: string) => String(vars[name] ?? ""));
}

describe("media labels", () => {
  it("reads pixel sizes and leaves tiers as recorded", () => {
    expect(parseMediaPixelSize("1536x1024")).toEqual({ width: 1536, height: 1024 });
    expect(parseMediaPixelSize("1536 × 1024")).toEqual({ width: 1536, height: 1024 });
    expect(parseMediaPixelSize("2K")).toBeNull();
    expect(formatMediaResolutionText("1536x1024", translator(ko))).toBe("1536 × 1024");
    expect(formatMediaResolutionText("2K", translator(ko))).toBe("2K");
  });
});
