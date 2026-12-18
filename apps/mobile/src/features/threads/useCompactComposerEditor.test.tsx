// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const windowState = vi.hoisted(() => ({ width: 400, height: 800, fontScale: 1 }));

vi.mock("react-native", () => ({
  I18nManager: { isRTL: false },
  Platform: { OS: "android" },
  useWindowDimensions: () => windowState,
}));
vi.mock("react-native-reanimated", () => ({
  ReduceMotion: { System: "system" },
  runOnJS:
    <A extends unknown[]>(fn: (...args: A) => void) =>
    (...args: A) =>
      fn(...args),
  useAnimatedStyle: (style: () => object) => style(),
  useSharedValue: <T,>(initial: T) => {
    const shared = { value: initial, set: (next: T) => void (shared.value = next) };
    return shared;
  },
  withTiming: <T,>(target: T) => target,
}));

import { useCompactComposerEditor } from "./useCompactComposerEditor";
import { compactEditorInsets } from "./compactEditorInsets";

const BODY = { fontSize: 16, lineHeight: 22 };

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
  windowState.fontScale = 1;
});

async function mountHook(initial: { value: string; forceExpanded?: boolean }) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  let latest: ReturnType<typeof useCompactComposerEditor> | null = null;
  function Harness(props: { value: string; forceExpanded?: boolean }) {
    latest = useCompactComposerEditor(BODY, props.value, {
      forceExpanded: props.forceExpanded,
    });
    return null;
  }
  await act(async () => root.render(<Harness {...initial} />));
  unmount = () => act(async () => root.unmount());
  return {
    get current() {
      if (latest === null) throw new Error("hook did not render");
      return latest;
    },
    rerender: (next: { value: string; forceExpanded?: boolean }) =>
      act(async () => root.render(<Harness {...next} />)),
  };
}

it("stays compact when empty or short, and expands when forceExpanded is true for attachments", async () => {
  const hook = await mountHook({ value: "", forceExpanded: false });
  expect(hook.current.isExpanded).toBe(false);
  expect(hook.current.isWide).toBe(false);

  await hook.rerender({ value: "", forceExpanded: true });
  expect(hook.current.isExpanded).toBe(true);
  expect(hook.current.isWide).toBe(true);

  await hook.rerender({ value: "Hi", forceExpanded: false });
  expect(hook.current.isExpanded).toBe(false);
  expect(hook.current.isWide).toBe(false);

  // Wrapping onto 2+ lines expands even without forceExpanded.
  await act(async () => {
    hook.current.editorProps.onContentSizeChange({ width: 120, height: BODY.lineHeight * 2 });
  });
  expect(hook.current.isExpanded).toBe(true);
  expect(hook.current.isWide).toBe(true);
});

it.each([1, 1.3, 1.5, 2])(
  "scales Android composer height & expansion thresholds with One UI fontScale=%s",
  async (fontScale) => {
    windowState.fontScale = fontScale;
    const hook = await mountHook({ value: "A", forceExpanded: false });
    const singleLineHeight = Math.ceil(BODY.lineHeight * fontScale);
    await act(async () => {
      hook.current.editorProps.onContentSizeChange({ width: 40, height: singleLineHeight });
    });
    // Typing 1 character at large One UI Font Size must not prematurely expand or clip.
    expect(hook.current.isExpanded).toBe(false);
    expect((hook.current.editorStyle as unknown as { height: number }).height).toBeGreaterThanOrEqual(
      singleLineHeight + 2 * hook.current.editorProps.contentInsetVertical,
    );

    // Two scaled lines expand cleanly.
    await act(async () => {
      hook.current.editorProps.onContentSizeChange({ width: 120, height: singleLineHeight * 2 });
    });
    expect(hook.current.isExpanded).toBe(true);
  },
);

it("keeps the Android composer expanded once a line wraps out of the compact slot", async () => {
  const hook = await mountHook({ value: "x", forceExpanded: false });
  const slot = { slotX: 52, slotWidth: 200, rowWidth: 400 };
  await act(async () => {
    hook.current.onRowLayout({ nativeEvent: { layout: { width: slot.rowWidth } } });
    hook.current.onEditorLayout({ nativeEvent: { layout: { x: slot.slotX, width: slot.slotWidth } } });
  });
  const { left, right } = compactEditorInsets({ ...slot, isRTL: false });
  // The EditText keeps 2 dp beside the text on each side, so a line 1 dp past this width wraps.
  const lineWidth = slot.rowWidth - left - right - 2 * 2 + 1;
  await act(async () => {
    hook.current.editorProps.onContentSizeChange({ width: 0, height: BODY.lineHeight * 2 });
  });
  expect(hook.current.isWide).toBe(true);
  for (let pass = 0; pass < 3; pass += 1) {
    // Widened, the line fits on one row and reports its width; narrowed again, it would wrap.
    await act(async () => {
      hook.current.editorProps.onContentSizeChange(
        hook.current.isWide
          ? { width: lineWidth, height: BODY.lineHeight }
          : { width: 0, height: BODY.lineHeight * 2 },
      );
    });
    expect(hook.current.isWide).toBe(true);
  }
});
