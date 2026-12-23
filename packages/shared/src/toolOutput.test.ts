import { describe, expect, it } from "vite-plus/test";

import {
  imageBlockFromDataUrl,
  mcpToolResultWithRawImages,
  omitToolOutputImageData,
  toolOutputImages,
} from "./toolOutput.ts";

describe("omitToolOutputImageData", () => {
  it("drops the image bytes and keeps the block", () => {
    const screenshot = { type: "image", mimeType: "image/png", data: "AAAA" };
    expect(omitToolOutputImageData({ content: [screenshot], app: "Finder" })).toEqual({
      content: [{ type: "image", mimeType: "image/png" }],
      app: "Finder",
    });
  });
});

describe("imageBlockFromDataUrl", () => {
  it("reads base64 raster data URLs and refuses everything else", () => {
    expect(imageBlockFromDataUrl("data:image/png;base64,AAAA")).toEqual({
      type: "image",
      mimeType: "image/png",
      data: "AAAA",
    });
    expect(imageBlockFromDataUrl("data:image/svg+xml;base64,AAAA")).toBeUndefined();
    expect(imageBlockFromDataUrl("data:image/png,raw")).toBeUndefined();
    expect(imageBlockFromDataUrl("https://example.com/a.png")).toBeUndefined();
  });
});

describe("mcpToolResultWithRawImages", () => {
  // Claude reports an MCP result with structured output as its text and that output.
  const claudeResult = { content: "Finder", structuredContent: { app: "Finder" } };
  const rawContent = [
    { type: "text", text: "Finder" },
    { type: "image", source: { type: "base64", media_type: "image/png", data: "AAAA" } },
  ];

  it("regression: brings back the screenshot only the raw tool result kept", () => {
    const output = mcpToolResultWithRawImages(claudeResult, rawContent);
    expect(toolOutputImages(output)).toEqual([{ mimeType: "image/png", data: "AAAA" }]);
    expect(output).toMatchObject({ structuredContent: { app: "Finder" } });
  });

  it("leaves a result alone when the raw result has no image", () => {
    expect(mcpToolResultWithRawImages(claudeResult, [{ type: "text", text: "Finder" }])).toBe(
      claudeResult,
    );
  });
});
