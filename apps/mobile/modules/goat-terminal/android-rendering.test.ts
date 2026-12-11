import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

// The Android terminal's render wiring, which plain JVM tests cannot reach (TerminalRenderSchedulerTest,
// TerminalFrameTest, TerminalMemoryTrimTest and TerminalOutputBufferTest cover the logic).
const KOTLIN = "./android/src/main/java/expo/modules/goatterminal/";

function read(name: string): string {
  return readFileSync(fileURLToPath(new URL(KOTLIN + name, import.meta.url)), "utf8");
}

/** The body of the first block that starts at opener, by brace matching. */
function block(source: string, opener: string): string {
  const start = source.indexOf(opener);
  expect(start, opener).toBeGreaterThanOrEqual(0);
  const open = source.indexOf("{", start);
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    if (source[index] === "}" && --depth === 0) return source.slice(open + 1, index);
  }
  throw new Error("unbalanced " + opener);
}

describe("Android terminal rendering", () => {
  const view = read("GoatTerminalView.kt");
  const canvas = read("TerminalCanvasView.kt");

  it("feeds each output chunk at once but renders it in the next frame", () => {
    const write = block(view, "fun writeOutput(");
    expect(write).toContain("feedOutput(bytes)");
    expect(write).toContain("renderScheduler.invalidate()");
    expect(write).not.toMatch(/renderSnapshot\(\)|nativeSnapshot/);
    expect(block(view, "Choreographer.FrameCallback {")).toContain("if (renderScheduler.onFrame()) drawSnapshot()");
  });

  it("stops rendering and the cursor blink while hidden", () => {
    expect(block(view, "override fun onVisibilityAggregated(")).toContain("updateRenderingVisibility()");
    const update = block(view, "private fun updateRenderingVisibility(");
    expect(update).toContain("val visible = attached && shownToUser && !isCleanedUp");
    expect(update).toContain("renderScheduler.setVisible(visible)");
    expect(update).toContain("terminalCanvas.setRenderingActive(visible)");
    expect(block(view, "fun cleanup(")).toContain("updateRenderingVisibility()");
    expect(block(canvas, "private val cursorBlink = object : Runnable")).toContain("if (!renderingActive) return");
    expect(block(canvas, "fun setFrame(")).not.toContain("postDelayed");
    expect(block(canvas, "private fun restartCursorBlink(")).toContain("renderingActive &&");
  });

  it("registers its memory trim callback only while attached", () => {
    expect(block(view, "override fun onAttachedToWindow(")).toContain("registerComponentCallbacks(memoryCallbacks)");
    expect(block(view, "override fun onDetachedFromWindow(")).toContain("unregisterComponentCallbacks(memoryCallbacks)");
    expect(block(view, "fun cleanup(")).toContain("unregisterComponentCallbacks(memoryCallbacks)");
  });

  it("draws cell text from the shared char buffer", () => {
    expect(canvas).not.toMatch(/cellText\[/);
    expect(block(canvas, "override fun onDraw(")).toContain("currentFrame.cellChars");
  });
});
