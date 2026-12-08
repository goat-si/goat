// Tool rows show the images Cursor and OpenCode return inline (lane ENG-MEDIA): OpenCode 1 attaches
// a read image or an MCP screenshot as a base64 data URL beside the text, and Cursor's
// generateImage returns the image's bytes with the saved path.
import { test } from "node:test";
import assert from "node:assert/strict";
import type { InteractionUpdate } from "@cursor/sdk";
import type { ToolPart } from "@opencode-ai/sdk/v2";
import type { EngineEvent } from "../src/protocol.ts";
import { CursorProjection } from "../src/engines/cursor/projection.ts";
import { projectTool } from "../src/engines/opencode/project.ts";
import { createSafeHost, MIN_REDACTABLE_SECRET_LEN } from "../src/redact.ts";

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGOQk7sDRAwQCgAbtgRhi9/FKQAAAABJRU5ErkJggg==";
const host = { emit: () => {}, now: () => "2026-01-01T00:00:00Z", log: () => {}, fail: () => {} };

function openCodeTool(tool: string, output: string, urls: string[]): ToolPart {
  return {
    id: "part-" + tool, sessionID: "ses", messageID: "msg", type: "tool", callID: "call-" + tool, tool,
    state: {
      status: "completed", input: { filePath: "shot.png" }, output, title: tool, metadata: {}, time: { start: 1, end: 2 },
      attachments: urls.map((url, n) => ({ id: "f" + n, sessionID: "ses", messageID: "msg", type: "file" as const, mime: "image/png", url })),
    },
  } as ToolPart;
}

test("OpenCode attached images follow the tool's text as image blocks", () => {
  // The shape a real OpenCode 1 read of an image stores: "Image read successfully" plus a data URL.
  const read = projectTool(openCodeTool("read", "Image read successfully", ["data:image/png;base64," + PNG]), "turn", host as never, "opencode");
  assert.equal(read.type, "dynamic_tool"); if (read.type !== "dynamic_tool") return;
  assert.deepEqual(read.output, [{ type: "text", text: "Image read successfully" }, { type: "image", mimeType: "image/png", data: PNG }]);

  const mcp = projectTool(openCodeTool("mcp__snap__snap", "snapshot taken", ["data:image/jpeg;base64," + PNG, "file:///etc/passwd", "https://example.com/x.png", "data:image/png;base64,bm90IGFuIGltYWdl"]), "turn", host as never, "opencode");
  assert.equal(mcp.type, "dynamic_tool"); if (mcp.type !== "dynamic_tool") return;
  // Typed by its bytes; a path, a remote URL and bytes that are not an image are never kept.
  assert.deepEqual(mcp.output, [{ type: "text", text: "snapshot taken" }, { type: "image", mimeType: "image/png", data: PNG }]);

  const plain = projectTool(openCodeTool("read", "file text", []), "turn", host as never, "opencode");
  assert.equal(plain.type, "dynamic_tool"); if (plain.type !== "dynamic_tool") return;
  assert.equal(plain.output, "file text");

  // At most 8 images a row, checked one at a time (review R1): the text is never lost to them.
  const many = projectTool(openCodeTool("mcp__snap__burst", "burst", Array.from({ length: 12 }, () => "data:image/png;base64," + PNG)), "turn", host as never, "opencode");
  assert.equal(many.type, "dynamic_tool"); if (many.type !== "dynamic_tool") return;
  assert.ok(Array.isArray(many.output));
  assert.equal((many.output as unknown[]).length, 9);
  assert.deepEqual((many.output as unknown[])[0], { type: "text", text: "burst" });
});

test("Cursor generateImage shows the generated image with its path", () => {
  const events: EngineEvent[] = [];
  const projection = new CursorProjection("turn", "session", "instance", { ...host, emit: (event: EngineEvent) => events.push(event) });
  const update = (callId: string, toolCall: unknown) =>
    projection.update({ type: "tool-call-completed", callId, toolCall, modelCallId: "model" } as InteractionUpdate);
  update("gen", { type: "generateImage", args: { description: "a blue square", filePath: "art/blue.png" }, result: { status: "success", value: { filePath: "art/blue.png", imageData: PNG } } });
  update("bad", { type: "generateImage", args: { description: "x" }, result: { status: "success", value: { filePath: "art/x.png", imageData: "bm90IGFuIGltYWdl" } } });
  update("failed", { type: "generateImage", args: { description: "y" }, result: { status: "error", error: { message: "quota" } } });
  const [gen, bad, failed] = events.flatMap((e) => (e.type === "item_completed" ? [e.item] : []));
  assert.ok(gen && bad && failed);
  assert.equal(gen.type, "dynamic_tool"); if (gen.type !== "dynamic_tool") return;
  assert.deepEqual(gen.output, [{ type: "text", text: "art/blue.png" }, { type: "image", mimeType: "image/png", data: PNG }]);
  assert.equal(gen.toolSummary, "art/blue.png");
  // No image to show: the file row as before.
  assert.equal(bad.type, "file_change");
  assert.equal(failed.type, "file_change");
});

test("redaction leaves image bytes whole and still redacts the text beside them", () => {
  // A configured secret that happens to occur inside an image's base64 (review P2, lane ENG-MEDIA).
  const secret = PNG.slice(20, 36);
  assert.ok(secret.length >= MIN_REDACTABLE_SECRET_LEN && PNG.includes(secret));
  const events: EngineEvent[] = [];
  const safe = createSafeHost({ ...host, emit: (event: EngineEvent) => events.push(event) }, { env: {}, extraSecrets: [secret] });
  const output = [
    { type: "text", text: "key " + secret + " in text" },
    { type: "image", mimeType: "image/png", data: PNG },
    // Not image bytes under an image block: treated as text and redacted.
    { type: "image", mimeType: "image/png", data: "bm90" + secret },
    // Declared type differs from the bytes: redacted as before.
    { type: "image", mimeType: "image/gif", data: PNG },
  ];
  safe.emit({ type: "item_completed", turnId: "turn", locator: null,
    item: { id: "i", providerTurnId: "turn", nativeItemRef: { driver: "opencode", nativeId: null, strength: "none" }, parentItemId: null, status: "completed", title: null, startedAt: null, completedAt: null, updatedAt: "2026-01-01T00:00:00Z", type: "dynamic_tool", toolName: "snap", input: null, output } as never });
  const emitted = events.find((e) => e.type === "item_completed");
  assert.ok(emitted && emitted.type === "item_completed" && emitted.item.type === "dynamic_tool");
  const blocks = (emitted.item as { output: Array<Record<string, string>> }).output;
  assert.equal(blocks[0]!.text, "key [redacted] in text");
  assert.equal(blocks[1]!.data, PNG);
  assert.ok(!blocks[2]!.data!.includes(secret), blocks[2]!.data);
  assert.ok(!blocks[3]!.data!.includes(secret));
});
