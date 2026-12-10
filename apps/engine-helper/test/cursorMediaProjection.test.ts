import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { projectCursorMediaToolCall } from "../src/engines/cursor/mediaProjection.ts";

const PNG_B64 = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]).toString("base64");

const BASE = {
  id: "sess:turn:tool:call-1",
  turnId: "turn-1",
  driver: "cursor",
  nativeId: "call-1",
  now: "2026-12-11T00:00:00.000Z",
  status: "completed" as const,
};

describe("projectCursorMediaToolCall", () => {
  it("projects generateImage with inline image block array preserving toolImages contract", () => {
    const projected = projectCursorMediaToolCall(BASE, {
      type: "generateImage",
      args: { description: "Monochrome compass badge", filePath: "assets/badge.png", aspectRatio: "1:1" },
      result: { status: "success", value: { filePath: "assets/badge.png", imageData: PNG_B64 } },
    });
    assert.ok(projected);
    assert.equal(projected.type, "dynamic_tool");
    assert.equal(projected.toolName, "generateImage");
    assert.equal(projected.toolSummary, "assets/badge.png");
    assert.deepEqual(projected.output, [
      { type: "text", text: "assets/badge.png" },
      { type: "image", mimeType: "image/png", data: PNG_B64 },
    ]);
  });

  it("projects runtime generateVideo payloads cleanly without SDK lockfile churn", () => {
    const projected = projectCursorMediaToolCall(BASE, {
      type: "generateVideo",
      args: {
        prompt: "Camera tracks along rain-slicked street",
        filePath: "assets/street.mp4",
        durationSeconds: 6,
        aspectRatio: "16:9",
        referenceImagePaths: ["assets/ref.png"],
        keyframes: [{ imagePath: "assets/kf.png", timestampSeconds: 2.5 }],
      },
      result: { status: "success", value: { filePath: "assets/street.mp4" } },
    });
    assert.ok(projected);
    assert.equal(projected.type, "dynamic_tool");
    assert.equal(projected.toolName, "generateVideo");
    const out = projected.output as Record<string, unknown>;
    const mg = out.mediaGen as Record<string, unknown>;
    assert.equal(mg.kind, "video");
    assert.equal(mg.operation, "generate_video");
    assert.equal(mg.mimeType, "video/mp4");
    assert.equal(mg.durationMs, 6000);
    assert.equal(mg.referenceCount, 1);
    assert.equal(mg.keyframeCount, 1);
  });

  it("ignores unrelated tool calls", () => {
    assert.equal(projectCursorMediaToolCall(BASE, { type: "shell", args: { command: "ls" } }), undefined);
  });
});
