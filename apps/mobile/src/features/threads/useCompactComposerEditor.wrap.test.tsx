// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  I18nManager: { isRTL: false },
  Platform: { OS: "ios" },
  useWindowDimensions: () => ({ width: 400, height: 800, fontScale: 1 }),
}));

const finishers: ((finished: boolean) => void)[] = [];
// Each value a shared value is given, in order: `timed` eases over 180 ms, the rest show next frame.
const sets: { readonly target: number; readonly timed: boolean }[] = [];
vi.mock("react-native-reanimated", async () => {
  const { useRef } = await import("react");
  return {
    ReduceMotion: { System: "system" },
    runOnJS:
      <A extends unknown[]>(fn: (...args: A) => void) =>
      (...args: A) =>
        fn(...args),
    useAnimatedStyle: (style: () => object) => style(),
    useSharedValue: <T,>(initial: T) => {
      const ref = useRef<{ value: T; set: (next: unknown) => void } | null>(null);
      if (ref.current === null) {
        const shared = {
          value: initial,
          set: (next: unknown) => {
            const timed = typeof next === "object" && next !== null && "timedTo" in next;
            shared.value = (timed ? (next as { timedTo: T }).timedTo : next) as T;
            sets.push({ target: shared.value as number, timed });
          },
        };
        ref.current = shared;
      }
      return ref.current;
    },
    withTiming: <T,>(target: T, _config?: unknown, done?: (finished: boolean) => void) => {
      if (done) finishers.push(done);
      return { timedTo: target };
    },
  };
});

import { compactEditorInsets } from "./compactEditorInsets";
import { collapsedEditorInset } from "./composer-editor-inset";
import { useCompactComposerEditor } from "./useCompactComposerEditor";

const BODY = { fontSize: 16, lineHeight: 22 };
// Room the native editors keep beside the text on each side for the caret: iOS
// `ComposerTextView.caretGutter`, Android `composerCaretGutterPx` (2 dp).
const NATIVE_CARET_GUTTER = 2;
const ROW_WIDTH = 400;
// The expanded editor spans the surface 14 pt from each side.
const WIDE_EDITOR_WIDTH = ROW_WIDTH - 28;

interface SlotGeometry {
  readonly slotX: number;
  readonly slotWidth: number;
}
const BESIDE_BUTTON: SlotGeometry = { slotX: 52, slotWidth: 200 };
const GEOMETRIES: readonly (readonly [string, SlotGeometry])[] = [
  // The thread composer: attach button on the left, model and voice controls on the right.
  ["beside the attach button", BESIDE_BUTTON],
  // No leading button (attach hidden, GOAT Bot without a plus): the editor keeps a 14 pt edge.
  ["flush with the row", { slotX: 0, slotWidth: 250 }],
];

function compactEditorWidth(slot: SlotGeometry) {
  const { left, right } = compactEditorInsets({ ...slot, rowWidth: ROW_WIDTH, isRTL: false });
  return ROW_WIDTH - left - right;
}

function compactWrapWidth(slot: SlotGeometry) {
  return compactEditorWidth(slot) - 2 * NATIVE_CARET_GUTTER;
}

/** What `GoatComposerEditorView.emitContentSizeIfNeeded` reports for one line of text. */
function nativeContentSize(textWidth: number, editorWidth: number) {
  return textWidth > editorWidth - 2 * NATIVE_CARET_GUTTER
    ? { width: 0, height: BODY.lineHeight * 2 }
    : { width: Math.ceil(textWidth), height: BODY.lineHeight };
}

// Animation frames run only when a test advances them, the way a busy JS thread delays them.
let frames = new Map<number, FrameRequestCallback>();
let nextFrame = 1;
beforeEach(() => {
  finishers.length = 0;
  sets.length = 0;
  frames = new Map();
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    const id = nextFrame++;
    frames.set(id, callback);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
});
async function advanceFrames(count: number) {
  for (let index = 0; index < count; index += 1) {
    const due = [...frames.values()];
    frames.clear();
    await act(async () => due.forEach((callback) => callback(performance.now())));
  }
}
async function finishAnimations(finished = true) {
  await act(async () => finishers.splice(0).forEach((finish) => finish(finished)));
}

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
  vi.unstubAllGlobals();
});

async function mountComposer(slot: SlotGeometry, value: string) {
  await unmount?.();
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  let latest: ReturnType<typeof useCompactComposerEditor> | null = null;
  let renders = 0;
  function Harness(props: { value: string }) {
    renders += 1;
    latest = useCompactComposerEditor(BODY, props.value);
    return null;
  }
  await act(async () => root.render(<Harness value={value} />));
  unmount = () => act(async () => root.unmount());
  const current = () => {
    if (latest === null) throw new Error("hook did not render");
    return latest;
  };
  const layoutSlot = () =>
    act(async () =>
      current().onEditorLayout({
        // The expanded toolbar hands the slot to the model control, so it lays out 0 wide.
        nativeEvent: { layout: { x: slot.slotX, width: current().isWide ? 0 : slot.slotWidth } },
      }),
    );
  await act(async () => current().onRowLayout({ nativeEvent: { layout: { width: ROW_WIDTH } } }));
  await layoutSlot();
  return {
    get current() {
      return current();
    },
    get renders() {
      return renders;
    },
    rerender: (next: string) => act(async () => root.render(<Harness value={next} />)),
    /** The editor reports one line `textWidth` wide as laid out at its current width. */
    report: (textWidth: number) =>
      act(async () =>
        current().editorProps.onContentSizeChange(
          nativeContentSize(
            textWidth,
            current().isWide ? WIDE_EDITOR_WIDTH : compactEditorWidth(slot),
          ),
        ),
      ),
    /** One trip through the native editor: layout, size report, two frames, animations finish. */
    async roundTrip(textWidth: number) {
      await layoutSlot();
      await this.report(textWidth);
      await advanceFrames(2);
      await finishAnimations();
    },
  };
}

it.each(GEOMETRIES)(
  "keeps the two-row composer once a line wraps out of the compact slot %s",
  async (_label, slot) => {
    // Every width one glyph can push a line past the compact wrap point.
    for (let overflow = 0.25; overflow <= 16; overflow += 0.25) {
      const hook = await mountComposer(slot, "x");
      const states: boolean[] = [];
      for (let pass = 0; pass < 6; pass += 1) {
        await hook.roundTrip(compactWrapWidth(slot) + overflow);
        states.push(hook.current.isWide);
      }
      // Before the fix a line up to 4 pt (beside a button) or 14 pt (flush) past the wrap point
      // read as fitting the compact slot once widened: the composer collapsed, wrapped, rose and
      // widened again for as long as the line stayed that wide.
      expect({ overflow, states }).toEqual({ overflow, states: states.map(() => true) });
    }
  },
);

it.each(GEOMETRIES)(
  "settles on one layout for every line width near the compact wrap point %s",
  async (_label, slot) => {
    const wrapWidth = compactWrapWidth(slot);
    for (let textWidth = wrapWidth - 8; textWidth <= wrapWidth + 8; textWidth += 0.25) {
      const hook = await mountComposer(slot, "x");
      await hook.roundTrip(textWidth);
      await hook.roundTrip(textWidth);
      const settled = { textWidth, isExpanded: hook.current.isExpanded, isWide: hook.current.isWide };
      for (let pass = 0; pass < 4; pass += 1) {
        await hook.roundTrip(textWidth);
        expect({ textWidth, isExpanded: hook.current.isExpanded, isWide: hook.current.isWide }).toEqual(
          settled,
        );
      }
      // A line that wrapped in the slot never settles back into it.
      if (textWidth > wrapWidth) expect(settled).toEqual({ textWidth, isExpanded: true, isWide: true });
    }
  },
);

it("keeps the two-row composer when the compact slot leaves no room for text", async () => {
  // Wide controls leave a 14 pt slot: a 6 pt editor with 2 pt for text. Its wrap width is 0, which
  // is a measurement, not a missing one.
  const slot = { slotX: 100, slotWidth: 14 };
  const hook = await mountComposer(slot, "가나");
  for (let pass = 0; pass < 4; pass += 1) {
    await hook.roundTrip(30);
    expect(hook.current.isWide).toBe(true);
  }
});

it("does not re-render for a size report that leaves the layout as it was", async () => {
  const wrapWidth = compactWrapWidth(BESIDE_BUTTON);
  const hook = await mountComposer(BESIDE_BUTTON, "x");
  await hook.report(20);
  const before = hook.renders;
  // Each glyph typed into one line widens it; the composer's layout only changes at the wrap point.
  for (const width of [28, 36, 44, wrapWidth - 20]) await hook.report(width);
  expect(hook.renders).toBe(before);
  expect(hook.current.isExpanded).toBe(false);
  await hook.report(wrapWidth + 6);
  expect(hook.current.isExpanded).toBe(true);
});

it("starts the rise on a typed or pasted newline before the editor reports its height", async () => {
  const hook = await mountComposer(BESIDE_BUTTON, "hello");
  // Under load the editor's size report arrives a JS turn after the value that caused it.
  await hook.rerender("hello\n");
  expect(hook.current.isExpanded).toBe(true);
  await advanceFrames(2);
  await finishAnimations();
  expect(hook.current.isWide).toBe(true);
  // Deleting the newline returns to one row.
  await hook.rerender("hello");
  expect(hook.current.isExpanded).toBe(false);
  expect(hook.current.isWide).toBe(false);
});

it("finishes the latest rise when an earlier one is interrupted under load", async () => {
  const wrapWidth = compactWrapWidth(BESIDE_BUTTON);
  const hook = await mountComposer(BESIDE_BUTTON, "x");
  await hook.report(wrapWidth + 10);
  await advanceFrames(2);
  // A backspace and the next syllable land while the first rise is still animating.
  await hook.report(wrapWidth - 10);
  await hook.report(wrapWidth + 10);
  await advanceFrames(2);
  const [firstRise, ...rest] = finishers.splice(0);
  await act(async () => firstRise?.(false));
  expect(hook.current.isWide).toBe(false);
  await act(async () => rest.forEach((finish) => finish(true)));
  expect(hook.current.isExpanded).toBe(true);
  expect(hook.current.isWide).toBe(true);
});

it("shows the wrapped line and starts the rise on the commit that expands, while frames stall", async () => {
  const hook = await mountComposer(BESIDE_BUTTON, "x");
  const twoLines = BODY.lineHeight * 2 + 2 * collapsedEditorInset(BODY);
  sets.length = 0;
  // A Hangul syllable lands on the second line of the compact editor while the JS thread is too
  // busy to run an animation frame. The iOS editor does not scroll below four lines, so the box
  // must be two lines tall now or the syllable and caret sit under its clipped edge.
  await hook.report(compactWrapWidth(BESIDE_BUTTON) + 8);

  expect(hook.current.isExpanded).toBe(true);
  expect(sets).toContainEqual({ target: twoLines, timed: false });
  // The rise and the pill's growth ease on the UI thread from this commit on.
  expect(sets).toContainEqual({ target: 1, timed: true });
  expect(sets).toContainEqual({ target: twoLines + 52, timed: true });
  expect(finishers).toHaveLength(1);
  await finishAnimations();
  expect(hook.current.isWide).toBe(true);
});
