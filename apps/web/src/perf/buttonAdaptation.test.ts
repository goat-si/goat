import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";

// PERF-P0-04 (docs/parity/button-will-change.md) + Phase 16 Recessed Precision (INV-07, INV-10):
// the lifted Button drops v1's standing will-change: scale and box-shadow transition, and enforces
// the >= 12px typography floor on compact/micro/xs sizes. Reversing those documented deltas must
// reproduce v1's file byte for byte (button.tsx @ 916b5ccc1b2).
const V1 = "d16a8929ba6442128c294e59b813d6d77d18bbad57922ee807d2e7f90135d060";
// Desktop native parity (DESIGN.md 2.3, 2026-12-24): corner scale per size, filled and secondary buttons without border
// or shadow. Each pair is GOAT's text and the v1 text it replaced.
const NATIVE_PARITY_DELTAS: ReadonlyArray<readonly [string, string]> = [
  [
    "\"h-7 gap-1.5 px-[calc(--spacing(2)-1px)] text-[max(12px,0.75rem)] ",
    "\"h-7 gap-1.5 rounded-md px-[calc(--spacing(2)-1px)] text-[max(12px,0.75rem)] before:rounded-[calc(var(--radius-md)-1px)] ",
  ],
  [
    "\"size-5 rounded-md p-0 before:rounded-[calc(var(--radius-md)-1px)]",
    "\"size-5 rounded-sm p-0 before:rounded-[calc(var(--radius-sm)-1px)]",
  ],
  [
    "\"size-4 rounded-sm p-0 ",
    "\"size-4 p-0 ",
  ],
  [
    "\"size-7 rounded-md sm:size-6 before:rounded-[calc(var(--radius-md)-1px)] ",
    "\"size-7 sm:size-6 ",
  ],
  [
    "\"h-5.5 gap-1.5 rounded-md px-[calc(--spacing(1.5)-1px)] text-[max(12px,0.75rem)] before:rounded-[calc(var(--radius-md)-1px)]",
    "\"h-5.5 gap-1.5 rounded-sm px-[calc(--spacing(1.5)-1px)] text-[max(12px,0.75rem)] before:rounded-[calc(var(--radius-sm)-1px)]",
  ],
  [
    "xs: \"h-7 gap-1.5 rounded-md before:rounded-[calc(var(--radius-md)-1px)] px-",
    "xs: \"h-7 gap-1.5 px-",
  ],
  [
    "        default:\n          \"border-(--control-border) bg-primary text-primary-foreground [:hover,[data-pressed]]:bg-primary/90\",\n        destructive:\n          \"border-(--control-border) bg-(--danger-fill) text-(--fg-on-danger) [:hover,[data-pressed]]:bg-(--danger-fill-hover)\",\n        \"destructive-outline\":\n          \"border-(--control-border) bg-(--control-fill-danger) text-destructive-foreground [:hover,[data-pressed]]:bg-(--control-fill-danger-hover)\",\n",
    "        default:\n          \"not-disabled:inset-shadow-[0_1px_--theme(--color-white/16%)] border-primary bg-primary text-primary-foreground shadow-primary/24 shadow-xs [:active,[data-pressed]]:inset-shadow-[0_1px_--theme(--color-black/8%)] [:disabled,:active,[data-pressed]]:shadow-none [:hover,[data-pressed]]:bg-primary/90\",\n        destructive:\n          \"not-disabled:inset-shadow-[0_1px_--theme(--color-white/16%)] border-destructive bg-destructive text-white shadow-destructive/24 shadow-xs [:active,[data-pressed]]:inset-shadow-[0_1px_--theme(--color-black/8%)] [:disabled,:active,[data-pressed]]:shadow-none [:hover,[data-pressed]]:bg-destructive/90\",\n        \"destructive-outline\":\n          \"border-input bg-popover not-dark:bg-clip-padding text-destructive-foreground shadow-xs/5 not-disabled:not-active:not-data-pressed:before:shadow-[0_1px_--theme(--color-black/4%)] dark:bg-input/32 dark:not-disabled:before:shadow-[0_-1px_--theme(--color-white/2%)] dark:not-disabled:not-active:not-data-pressed:before:shadow-[0_-1px_--theme(--color-white/6%)] [:disabled,:active,[data-pressed]]:shadow-none [:hover,[data-pressed]]:border-destructive/32 [:hover,[data-pressed]]:bg-destructive/4\",\n",
  ],
  [
    "        outline:\n          \"[--control-icon-color:var(--contrast-muted-foreground)] border-(--control-border) bg-(--control-fill) text-foreground [:hover,[data-pressed]]:bg-(--control-fill-hover)\",\n",
    "        outline:\n          \"[--control-icon-color:var(--contrast-muted-foreground)] border-input bg-popover not-dark:bg-clip-padding text-foreground shadow-xs/5 not-disabled:not-active:not-data-pressed:before:shadow-[0_1px_--theme(--color-black/4%)] dark:bg-input/32 dark:not-disabled:before:shadow-[0_-1px_--theme(--color-white/2%)] dark:not-disabled:not-active:not-data-pressed:before:shadow-[0_-1px_--theme(--color-white/6%)] [:disabled,:active,[data-pressed]]:shadow-none [:hover,[data-pressed]]:bg-accent/50 dark:[:hover,[data-pressed]]:bg-input/64\",\n",
  ],
  [
    "        secondary:\n          \"border-(--control-border) bg-(--control-fill) text-foreground [:hover,[data-pressed]]:bg-(--control-fill-hover)\",\n        \"warning-outline\":\n          \"border-(--control-border) bg-warning-surface text-warning-foreground [:hover,[data-pressed]]:bg-warning/16 dark:[:hover,[data-pressed]]:bg-warning/24\",\n",
    "        secondary:\n          \"border-transparent bg-secondary text-secondary-foreground [:active,[data-pressed]]:bg-secondary/80 [:hover,[data-pressed]]:bg-secondary/90\",\n        \"warning-outline\":\n          \"border-warning/32 bg-warning-surface text-warning-foreground shadow-xs/5 [:disabled,:active,[data-pressed]]:shadow-none [:hover,[data-pressed]]:border-warning/40 [:hover,[data-pressed]]:bg-warning/16 dark:[:hover,[data-pressed]]:bg-warning/24\",\n",
  ],
];
const V1_TRANSITION =
  "transition-[box-shadow,scale] [&:not([aria-haspopup]):not(:disabled):not([aria-disabled=true])]:will-change-[scale]";

it("is v1's Button without standing will-change, box-shadow transition, or sub-12px typography", () => {
  const source = readFileSync(fileURLToPath(new URL("../components/ui/button.tsx", import.meta.url)), "utf8");
  expect(source).not.toContain("will-change");
  expect(source).not.toMatch(/transition-\[[^\]]*box-shadow/);
  expect(source).not.toMatch(/text-\[(?:[0-9]|1[01])px\]/);
  expect(source.split("transition-[scale]")).toHaveLength(2);
  const beforeParity = NATIVE_PARITY_DELTAS.reduce((text, [goat, v1Text]) => {
    expect(text.split(goat), goat).toHaveLength(2);
    return text.replace(goat, () => v1Text);
  }, source);
  const v1 = beforeParity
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
