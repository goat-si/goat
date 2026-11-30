import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { OUTPUT_NOT_KEPT, OutputLoadError } from "../../components/chat/OutputLoadError.tsx";
import { turnItemDetailErrorText } from "./hostItems.ts";

describe("OutputLoadError (owner P1 2026-12-01)", () => {
  it("shows output an older run never kept as a calm muted line, not v1's red failure", () => {
    expect(turnItemDetailErrorText("not_available")).toBe(OUTPUT_NOT_KEPT);
    const html = renderToStaticMarkup(<OutputLoadError error={OUTPUT_NOT_KEPT} />);
    expect(html).toContain("text-muted-foreground italic");
    expect(html).not.toContain("text-destructive");
    expect(html).not.toContain("Couldn");
  });
  it("keeps v1's red line for a real failure", () => {
    const html = renderToStaticMarkup(<OutputLoadError error="Not connected to this Mac's GOAT." />);
    expect(html).toContain("text-destructive");
    expect(html).toContain("Couldn&#x27;t load output: Not connected to this Mac&#x27;s GOAT.");
  });
});
