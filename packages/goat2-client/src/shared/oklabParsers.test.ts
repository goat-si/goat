import { describe, expect, it } from "vitest";

import { parseOklchColor, parseRgbColor } from "./oklabParsers.ts";

describe("linear OKLCH and RGB parsers", () => {
  it("parses oklch and bounds hostile 65,000-character inputs", () => {
    expect(parseOklchColor("oklch(0.7 0.1 25)")).toEqual({ lightness: "0.7", percent: "", chroma: "0.1", hue: "25" });
    expect(parseOklchColor("OKLCH(70%\u00a00.1\t-25DEG / 50%)")).toEqual({ lightness: "70", percent: "%", chroma: "0.1", hue: "-25" });
    const hostile = `oklch(${" ".repeat(65_000)}`;
    const meter = { steps: 0 };
    expect(parseOklchColor(hostile, meter)).toBeNull();
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 2);
  });

  it("parses rgb/rgba and bounds hostile 65,000-character inputs", () => {
    expect(parseRgbColor("rgb(1, 2, 3)")).toEqual(["1", "2", "3"]);
    expect(parseRgbColor("RGBA(1% 2% 3% / 50%)")).toEqual(["1%", "2%", "3%"]);
    const hostile = `rgba(${"1,".repeat(32_500)}`;
    const meter = { steps: 0 };
    expect(parseRgbColor(hostile, meter)).toBeNull();
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 2);
  });
});
