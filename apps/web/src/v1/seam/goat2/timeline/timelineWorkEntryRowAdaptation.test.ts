import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// The row adds screen metadata presentation and thumbnails. Strip every approved seam and check
// that the remainder is still the v1 lift byte for byte.
const V1 = "369891e01ddff3e839e1a470a68ceb86ebcb527d13780e2cfa21a2a8d964d35a";
const ADAPTATIONS: ReadonlyArray<readonly [string, string]> = [
  ['import { ToolRowDecorationsContext } from "../../goat2/timeline/toolRowDecorations";\n', ""],
  ['import { screenRunPresentation } from "../../goat2/timeline/screenCellRow";\n', ""],
  ['import { ScreenCellThumbnails } from "./ScreenCellThumbnails";\n', ""],
  ["  const screenMeta = use(ToolRowDecorationsContext).get(workEntry.projectedItem?.item.id ?? \"\")?.screenRun;\n", ""],
  ["  const screenPresentation = screenMeta ? screenRunPresentation(screenMeta) : undefined;\n", ""],
  ["(screenPresentation?.title ?? computerUse?.summary ??", "(computerUse?.summary ??"],
  ["  const toolSummary = screenPresentation?.summary || workEntryToolSummary(workEntry.structuredPayload) || null;", "  const toolSummary = workEntryToolSummary(workEntry.structuredPayload) ?? null;"],
  ["    Boolean(screenMeta?.calls?.length) || hasHistory ||", "    hasHistory ||"],
  [
    `            {screenPresentation?.outcome ? (
              <span className="shrink-0 rounded-sm bg-muted px-1.5 text-2xs text-muted-foreground" data-screen-outcome={screenPresentation.outcome}>
                {screenPresentation.outcome}
              </span>
            ) : null}
`,
    "",
  ],
  ["      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} expanded={expanded} />\n", "      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} />\n"],
  ["      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} />\n", ""],
];

describe("v1 TimelineWorkEntryRow: screen-cell thumbnails (recorded adaptation)", () => {
  it("is v1's byte for byte without the adaptation", () => {
    let source = readFileSync(fileURLToPath(new URL("../../../components/chat/TimelineWorkEntryRow.tsx", import.meta.url)), "utf8");
    for (const [adapted, original] of ADAPTATIONS) {
      expect(source.split(adapted).length - 1, JSON.stringify(adapted)).toBe(1);
      source = source.replace(adapted, () => original);
    }
    expect(createHash("sha256").update(source).digest("hex")).toBe(V1);
  });
});
