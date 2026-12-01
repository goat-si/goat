import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// P3-S thumbnails (owner exception 2026-12-01; recorded in scripts/v1-lift.d/timeline.txt): v1's work row renders the
// seam ScreenCellThumbnails strip. Without the import and that one line, the lifted file is v1's byte for byte.
const IMPORT = 'import { ScreenCellThumbnails } from "./ScreenCellThumbnails";\n';
const LINE = "      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} />\n";
const V1 = "369891e01ddff3e839e1a470a68ceb86ebcb527d13780e2cfa21a2a8d964d35a";

describe("v1 TimelineWorkEntryRow: screen-cell thumbnails (recorded adaptation)", () => {
  it("is v1's byte for byte without the adaptation", () => {
    let source = readFileSync(fileURLToPath(new URL("../../../components/chat/TimelineWorkEntryRow.tsx", import.meta.url)), "utf8");
    expect(source.split(IMPORT).length - 1).toBe(1);
    expect(source.split(LINE).length - 1).toBe(1);
    source = source.replace(IMPORT, () => "").replace(LINE, () => "");
    expect(createHash("sha256").update(source).digest("hex")).toBe(V1);
  });
});
