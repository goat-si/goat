import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";

// PERF-P0-04 (docs/parity/button-will-change.md): the lifted Button drops v1's standing will-change: scale. Putting the
// one class back must give v1's file byte for byte (button.tsx @ 916b5ccc1b2).
const V1 = "d16a8929ba6442128c294e59b813d6d77d18bbad57922ee807d2e7f90135d060";
const V1_CLASS = " [&:not([aria-haspopup]):not(:disabled):not([aria-disabled=true])]:will-change-[scale]";
const ANCHOR = "transition-[box-shadow,scale]";

it("is v1's Button without the standing will-change", () => {
  const source = readFileSync(fileURLToPath(new URL("../../../components/ui/button.tsx", import.meta.url)), "utf8");
  expect(source).not.toContain("will-change");
  expect(source.split(ANCHOR)).toHaveLength(2);
  const v1 = source.replace(ANCHOR, ANCHOR + V1_CLASS);
  expect(createHash("sha256").update(v1).digest("hex")).toBe(V1);
});
