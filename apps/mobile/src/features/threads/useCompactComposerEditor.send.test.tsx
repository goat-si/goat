// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  I18nManager: { isRTL: false },
  Platform: { OS: "ios" },
  useWindowDimensions: () => ({ width: 400, height: 800, fontScale: 1 }),
}));

// Each timed change a shared value receives, in order, so a test can see restarts.
const timings: { readonly shared: number; readonly target: number }[] = [];
// Each untimed change, which shows on the next frame.
const jumps: { readonly shared: number; readonly target: number }[] = [];
const finishers: ((finished: boolean) => void)[] = [];
vi.mock("react-native-reanimated", async () => {
  const { useRef } = await import("react");
  let nextShared = 0;
  return {
    ReduceMotion: { System: "system" },
    runOnJS:
      <A extends unknown[]>(fn: (...args: A) => void) =>
      (...args: A) =>
        fn(...args),
    useAnimatedStyle: (style: () => object) => style(),
    useSharedValue: <T,>(initial: T) => {
      const ref = useRef<{ id: number; value: T; set: (next: unknown) => void } | null>(null);
      if (ref.current === null) {
        const shared = {
          id: nextShared++,
          value: initial,
          set: (next: unknown) => {
            if (typeof next === "object" && next !== null && "timedTo" in next) {
              const target = (next as { timedTo: T }).timedTo;
              timings.push({ shared: shared.id, target: target as number });
              shared.value = target;
            } else {
              jumps.push({ shared: shared.id, target: next as number });
              shared.value = next as T;
            }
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

import { collapsedEditorInset } from "./composer-editor-inset";
import { useCompactComposerEditor } from "./useCompactComposerEditor";

const BODY = { fontSize: 16, lineHeight: 22 };
const INSET = collapsedEditorInset(BODY);
const SINGLE_LINE_HEIGHT = Math.max(36, Math.ceil(BODY.lineHeight) + 2 * INSET);
const THREE_LINE_HEIGHT = BODY.lineHeight * 3 + 2 * INSET;

// Animation frames run only when a test advances them, the way a busy JS thread delays them.
let frames = new Map<number, FrameRequestCallback>();
let nextFrame = 1;
beforeEach(() => {
  timings.length = 0;
  jumps.length = 0;
  finishers.length = 0;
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

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
  vi.unstubAllGlobals();
});

async function mountHook(value: string) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  let latest: ReturnType<typeof useCompactComposerEditor> | null = null;
  function Harness(props: { value: string }) {
    latest = useCompactComposerEditor(BODY, props.value);
    return null;
  }
  await act(async () => root.render(<Harness value={value} />));
  unmount = () => act(async () => root.unmount());
  return {
    get current() {
      if (latest === null) throw new Error("hook did not render");
      return latest;
    },
    rerender: (next: string) => act(async () => root.render(<Harness value={next} />)),
    reportContentSize: (height: number) =>
      act(async () => latest?.editorProps.onContentSizeChange({ width: 0, height })),
  };
}

async function mountRisenThreeLineDraft() {
  const hook = await mountHook("");
  await hook.rerender("one\ntwo\nthree");
  await hook.reportContentSize(BODY.lineHeight * 3);
  await advanceFrames(2);
  await act(async () => finishers.splice(0).forEach((finish) => finish(true)));
  expect(hook.current.isExpanded).toBe(true);
  expect(hook.current.isWide).toBe(true);
  timings.length = 0;
  jumps.length = 0;
  return hook;
}

function timingsPerSharedValue() {
  const counts = new Map<number, number>();
  for (const timing of timings) counts.set(timing.shared, (counts.get(timing.shared) ?? 0) + 1);
  return [...counts.values()];
}

it("collapses once on Send, straight to one line, when the editor reports its size late", async () => {
  const hook = await mountRisenThreeLineDraft();

  // Send clears the draft; the native editor reports its one-line size only after the collapse
  // has started, as it does while the screen renders the sent message.
  await hook.rerender("");
  await advanceFrames(2);
  await hook.reportContentSize(BODY.lineHeight);
  await advanceFrames(2);

  expect(hook.current.isExpanded).toBe(false);
  expect(timings.map((timing) => timing.target)).not.toContain(THREE_LINE_HEIGHT);
  expect(timings.map((timing) => timing.target)).toContain(SINGLE_LINE_HEIGHT);
  // One timing per animated value: a second one restarts its easing mid-collapse.
  expect(timingsPerSharedValue()).toEqual([1, 1, 1]);
});

it("shows a wrapped line at once while typing in the expanded composer", async () => {
  const hook = await mountRisenThreeLineDraft();

  // A Hangul syllable lands on the fourth line. The iOS editor does not scroll yet, so the box
  // must already be four lines tall on this frame or the new line and caret are clipped.
  await hook.reportContentSize(BODY.lineHeight * 4);

  expect(jumps.map((jump) => jump.target)).toEqual([
    BODY.lineHeight * 4 + 2 * INSET,
    BODY.lineHeight * 4 + 2 * INSET + 52,
  ]);
  await advanceFrames(2);
  // Nothing eases after the jump, and the rise is not started again.
  expect(timings).toEqual([]);
});

it("still eases the composer down when a line is deleted", async () => {
  const hook = await mountRisenThreeLineDraft();

  await hook.reportContentSize(BODY.lineHeight * 2);
  await advanceFrames(2);

  expect(timings.map((timing) => timing.target)).toEqual([
    BODY.lineHeight * 2 + 2 * INSET,
    BODY.lineHeight * 2 + 2 * INSET + 52,
  ]);
});

it("still finishes the rise when a collapse is undone before it starts", async () => {
  const hook = await mountRisenThreeLineDraft();

  // Clearing and restoring the draft inside the two-frame wait cancels the collapse.
  await hook.rerender("");
  expect(hook.current.isWide).toBe(false);
  await hook.rerender("one\ntwo\nthree");
  await advanceFrames(2);
  await act(async () => finishers.splice(0).forEach((finish) => finish(true)));

  expect(hook.current.isExpanded).toBe(true);
  expect(hook.current.isWide).toBe(true);
});

