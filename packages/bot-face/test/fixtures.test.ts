// @vitest-environment node
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { buildRig, RIG_PATH, rigText } from "../scripts/build-rig.ts";
import { fixturePath, FIXTURES } from "../scripts/fixtures.ts";

const same = (actual: string, expected: string) => actual === expected;

describe("checked-in data", () => {
  it("rig/face-rig.json is what build-rig.ts writes", () => {
    expect(same(readFileSync(RIG_PATH, "utf8"), rigText(buildRig())), "run: node packages/bot-face/scripts/build-rig.ts").toBe(true);
  });

  it("covers both golden files", () => {
    expect(FIXTURES.map(([name]) => name)).toEqual(["face-frames.json", "face-state.json"]);
  });

  it.each(FIXTURES)("fixtures/%s is what the engine does", (name, build) => {
    const text = readFileSync(fixturePath(name), "utf8");
    expect(same(text, build()), "run: node packages/bot-face/scripts/fixtures.ts").toBe(true);
    expect(Buffer.byteLength(text)).toBeLessThan(600_000);
  });
});
