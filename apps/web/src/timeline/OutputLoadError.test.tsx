import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import {
  OUTPUT_EMPTY,
  OUTPUT_NOT_KEPT,
  OUTPUT_OMITTED_DISK_PRESSURE,
  OUTPUT_OMITTED_TOO_LARGE,
  OutputLoadError,
} from "../components/chat/OutputLoadError.tsx";
import { turnItemDetailErrorText } from "./hostItems.ts";

describe("OutputLoadError (owner P1 2026-12-01 & #5532)", () => {
  it("shows output an older run never kept as a calm muted line, not v1's red failure", () => {
    expect(turnItemDetailErrorText("not_available")).toBe(OUTPUT_NOT_KEPT);
    const html = renderToStaticMarkup(<OutputLoadError error={OUTPUT_NOT_KEPT} />);
    expect(html).toContain("text-muted-foreground italic");
    expect(html).not.toContain("text-destructive");
    expect(html).not.toContain("Couldn");
  });
  it("distinguishes empty output, size-limit omission, and disk-pressure omission (#5532)", () => {
    expect(turnItemDetailErrorText("output_empty")).toBe(OUTPUT_EMPTY);
    const emptyHtml = renderToStaticMarkup(<OutputLoadError error={OUTPUT_EMPTY} />);
    expect(emptyHtml).toContain("data-output-empty");
    expect(emptyHtml).toContain("No output.");

    expect(turnItemDetailErrorText("payload_too_large")).toBe(OUTPUT_OMITTED_TOO_LARGE);
    const sizeHtml = renderToStaticMarkup(<OutputLoadError error={OUTPUT_OMITTED_TOO_LARGE} />);
    expect(sizeHtml).toContain('data-output-not-kept="size_limit"');
    expect(sizeHtml).toContain("exceeded the size limit");

    expect(turnItemDetailErrorText("store_error", "write failed: No space left on device (ENOSPC)")).toBe(
      OUTPUT_OMITTED_DISK_PRESSURE,
    );
    const diskHtml = renderToStaticMarkup(<OutputLoadError error={OUTPUT_OMITTED_DISK_PRESSURE} />);
    expect(diskHtml).toContain('data-output-not-kept="disk_pressure"');
    expect(diskHtml).toContain("host disk is full");
  });
  it("keeps v1's red line for a real failure", () => {
    const html = renderToStaticMarkup(<OutputLoadError error="Not connected to this Mac's GOAT." />);
    expect(html).toContain("text-destructive");
    expect(html).toContain("Couldn&#x27;t load output: Not connected to this Mac&#x27;s GOAT.");
  });
});
