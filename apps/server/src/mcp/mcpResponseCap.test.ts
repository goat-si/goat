import { describe, expect, it } from "@effect/vitest";
import { McpSchema } from "effect/ai";

import { capToolResult, MCP_RESPONSE_MAX_BYTES } from "./mcpResponseCap.ts";

const bytes = (text: string) => Buffer.byteLength(text, "utf8");
const jsonResult = (value: Record<string, unknown>) =>
  new McpSchema.CallToolResult({
    content: [{ type: "text", text: JSON.stringify(value) }],
    structuredContent: value,
  });

describe("capToolResult", () => {
  it("returns a result that fits unchanged", () => {
    const result = jsonResult({ threads: [{ id: "a" }], nextCursor: "c1" });
    expect(capToolResult(result, MCP_RESPONSE_MAX_BYTES)).toBe(result);
  });

  it("cuts an oversized listing to an envelope that fits, keeping its next page cursor", () => {
    const value = {
      decisions: Array.from({ length: 2_000 }, (_, index) => ({ id: `decision-${index}` })),
      nextCursor: "page-2",
      total: 2_000,
    };
    const original = JSON.stringify(value);
    const capped = capToolResult(jsonResult(value), MCP_RESPONSE_MAX_BYTES);

    const text = capped.content[0]?.type === "text" ? capped.content[0].text : "";
    expect(bytes(text)).toBeLessThanOrEqual(MCP_RESPONSE_MAX_BYTES);
    expect(capped.isError).toBe(true);
    const envelope = JSON.parse(text);
    expect(envelope).toMatchObject({
      truncated: true,
      originalBytes: bytes(original),
      maxBytes: MCP_RESPONSE_MAX_BYTES,
      nextCursor: "page-2",
      total: 2_000,
    });
    expect(envelope.hint).toContain("The call completed");
    expect(original.startsWith(envelope.preview)).toBe(true);
    expect(envelope.preview.length).toBeGreaterThan(MCP_RESPONSE_MAX_BYTES / 2);
    expect(capped.structuredContent).toEqual(envelope);
  });

  it("never splits a character or overflows when the preview needs escaping", () => {
    const text = 'line "quoted"\n\u{1f30d}\u0001'.repeat(4_000);
    const capped = capToolResult(
      new McpSchema.CallToolResult({ content: [{ type: "text", text }] }),
      8_192,
    );
    const encoded = capped.content[0]?.type === "text" ? capped.content[0].text : "";
    expect(bytes(encoded)).toBeLessThanOrEqual(8_192);
    const preview: string = JSON.parse(encoded).preview;
    expect(text.startsWith(preview)).toBe(true);
    expect(preview).not.toMatch(/[\uD800-\uDBFF]$/);
    expect(capped.structuredContent).toMatchObject({ truncated: true });
  });

  it("keeps image blocks whole and counts only text against the cap", () => {
    const image = { type: "image" as const, data: new Uint8Array(200_000), mimeType: "image/png" };
    const small = new McpSchema.CallToolResult({
      content: [{ type: "text", text: "screenshot taken" }, image],
    });
    expect(capToolResult(small, MCP_RESPONSE_MAX_BYTES)).toBe(small);

    const large = new McpSchema.CallToolResult({
      content: [{ type: "text", text: "x".repeat(100_000) }, image],
    });
    const capped = capToolResult(large, MCP_RESPONSE_MAX_BYTES);
    expect(capped.content).toHaveLength(2);
    expect(capped.content[1]).toEqual(image);
  });
});
