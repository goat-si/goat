import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

// The Android terminal's render wiring, which plain JVM tests cannot reach (TerminalRenderSchedulerTest,
// TerminalFrameTest, TerminalMemoryTrimTest and TerminalOutputBufferTest cover the logic).
const KOTLIN = "../../../../native/android/libs/goat-terminal-core/src/main/java/si/goat/mobile/terminal/";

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
  const view = read("GoatTerminalCoreView.kt");
  const canvas = read("TerminalCanvasView.kt");

  it("feeds each output chunk at once but renders it in the next frame", () => {
    const write = block(view, "fun writeOutput(");
    expect(write).toContain("feedOutput(bytes, replay)");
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
    const activeBlock = block(canvas, "fun setRenderingActive(");
    expect(activeBlock).toContain("scroller.forceFinished(true)");
    expect(activeBlock).toContain("removeCallbacks(flingRunnable)");
  });

  it("guards theme, font, and mode setters against redundant prop churn and coalesces sharedGrid resizes", () => {
    for (const prop of [
      "var fontSize: Float",
      "var themeConfig: String",
      "var readOnly: Boolean",
      "var backgroundColorHex: String",
      "var foregroundColorHex: String",
      "var mutedForegroundColorHex: String",
    ]) {
      const propIndex = view.indexOf(prop);
      expect(propIndex, prop).toBeGreaterThanOrEqual(0);
      const setter = block(view.slice(propIndex), "set(value)");
      expect(setter, `${prop} equality guard`).toContain("if (field == value) return");
    }
    const autoFocusIndex = view.indexOf("var autoFocus: Boolean");
    expect(autoFocusIndex).toBeGreaterThanOrEqual(0);
    expect(block(view.slice(autoFocusIndex), "set(value)")).toContain(
      "if (autoFocusInitialized && field == value) return",
    );
    const applyGrid = block(view, "private fun applyGrid(");
    expect(applyGrid).toContain("renderScheduler.invalidate()");
    expect(block(view, "fun flushComposition(")).toContain("clearComposingText()");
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

  it("never loads the bundled fonts on the UI thread", () => {
    // TerminalFontLoaderTest covers the loader; here the canvas only asks for faces and follows the loaded ones.
    expect(canvas).not.toContain("createFromAsset");
    expect(canvas).toContain("TerminalFontLoader.request(context, typefacesLoaded)");
    expect(block(canvas, "override fun onAttachedToWindow(")).toContain(
      "applyTypefaces(TerminalFontLoader.request(context, typefacesLoaded))",
    );
    expect(block(canvas, "override fun onDetachedFromWindow(")).toContain(
      "TerminalFontLoader.removeListener(typefacesLoaded)",
    );
    const apply = block(canvas, "private fun applyTypefaces(");
    expect(apply).toContain("updateCellMetrics()");

    const loader = read("TerminalFontLoader.kt");
    expect(loader).toContain("internal object TerminalFontLoader");
    expect(loader).toMatch(/ThreadPoolExecutor\(\s*0,\s*1,/);
    expect(loader).toContain("Handler(Looper.getMainLooper())");
    expect(block(loader, "load = {")).toContain("Typeface.createFromAsset(assets, REGULAR_FONT)");
    expect(loader).toContain('"fonts/MesloLGS-NF-Regular.ttf"');
    expect(loader).toContain('"fonts/MesloLGS-NF-Bold.ttf"');
  });
});

describe("Android terminal native memory", () => {
  it("caps native scrollback at 2 MiB per terminal", () => {
    const jni = readFileSync(
      fileURLToPath(new URL("../../../../native/android/libs/goat-terminal-core/src/main/cpp/goat_terminal_jni.cpp", import.meta.url)),
      "utf8",
    );
    expect(jni).toContain("constexpr size_t kMaxScrollbackBytes = 2 * 1024 * 1024;");
    expect(jni).toContain(".max_scrollback = kMaxScrollbackBytes,");
  });
});
