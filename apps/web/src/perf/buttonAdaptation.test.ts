import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";

// PERF-P0-04 (docs/parity/button-will-change.md) + Phase 16 Recessed Precision (INV-07, INV-10):
// the lifted Button drops v1's standing will-change: scale and box-shadow transition, and enforces
// the >= 12px typography floor on compact/micro/xs sizes. Reversing those documented deltas must
// reproduce v1's file byte for byte (button.tsx @ 916b5ccc1b2).
const V1 = "d16a8929ba6442128c294e59b813d6d77d18bbad57922ee807d2e7f90135d060";
const V1_TRANSITION =
  "transition-[box-shadow,scale] [&:not([aria-haspopup]):not(:disabled):not([aria-disabled=true])]:will-change-[scale]";

it("is v1's Button without standing will-change, box-shadow transition, or sub-12px typography", () => {
  const source = readFileSync(fileURLToPath(new URL("../components/ui/button.tsx", import.meta.url)), "utf8");
  expect(source).not.toContain("will-change");
  expect(source).not.toMatch(/transition-\[[^\]]*box-shadow/);
  expect(source).not.toMatch(/text-\[(?:[0-9]|1[01])px\]/);
  expect(source.split("transition-[scale]")).toHaveLength(2);
  const v1 = source
    .replace("transition-[scale]", V1_TRANSITION)
    .replace("sm:text-[max(12px,0.875rem)]", "sm:text-sm")
    .replace(
      'h-7 gap-1.5 rounded-md px-[calc(--spacing(2)-1px)] text-[max(12px,0.75rem)]',
      'h-7 gap-1.5 rounded-md px-[calc(--spacing(2)-1px)] text-xs',
    )
    .replace(
      'h-5.5 gap-1.5 rounded-sm px-[calc(--spacing(1.5)-1px)] text-[max(12px,0.75rem)] before:rounded-[calc(var(--radius-sm)-1px)] sm:text-[max(12px,0.75rem)]',
      'h-5 gap-1.5 rounded-sm px-[calc(--spacing(1.5)-1px)] text-[11px] before:rounded-[calc(var(--radius-sm)-1px)] sm:text-[11px]',
    )
    .replace(
      'h-7 gap-1.5 px-[calc(--spacing(2)-1px)] text-[max(12px,0.875rem)] sm:h-6 sm:text-[max(12px,0.75rem)]',
      'h-7 gap-1.5 px-[calc(--spacing(2)-1px)] text-sm sm:h-6 sm:text-xs',
    )
    .replace(
      'data-popup-open:decoration-foreground data-popup-open:decoration-solid",',
      'data-popup-open:decoration-foreground data-popup-open:decoration-solid redesign:no-underline redesign:hover:underline redesign:data-popup-open:underline",',
    );
  expect(createHash("sha256").update(v1).digest("hex")).toBe(V1);
});
