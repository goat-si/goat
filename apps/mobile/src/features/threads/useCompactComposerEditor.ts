import { useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { I18nManager, Platform, useWindowDimensions } from "react-native";
import {
  ReduceMotion,
  runOnJS,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";

import type { ScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { COLLAPSED_EDITOR_DEFAULT_INSET, collapsedEditorInset } from "./composer-editor-inset";
import { compactEditorInsets, compactEditorWrapWidth } from "./compactEditorInsets";

const INLINE_EDITOR_HEIGHT = 36;
const TIMING = { duration: 180, reduceMotion: ReduceMotion.System };

/**
 * Runs `start` two frames later, once the editor has wrapped at its destination width;
 * intermediate widths produce taller measurements mid-transition. Returns the cancel.
 */
function afterWrapResolves(start: () => void) {
  let nextFrame: number | undefined;
  const frame = requestAnimationFrame(() => {
    nextFrame = requestAnimationFrame(start);
  });
  return () => {
    cancelAnimationFrame(frame);
    if (nextFrame !== undefined) cancelAnimationFrame(nextFrame);
  };
}

export function useCompactComposerEditor(
  text: ScaledTextRole,
  value: string,
  options?: { readonly forceExpanded?: boolean },
) {
  const { fontScale } = useWindowDimensions();
  const [contentSize, setContentSize] = useState({ width: 0, height: 0 });
  // The last size applied, read by the size handler before it decides to render.
  const appliedContentSize = useRef(contentSize);
  const [compactRow, setCompactRow] = useState({ rowWidth: 0, slotX: 0, slotWidth: 0 });
  // An empty editor is one line. Send clears the draft before the editor reports its new size;
  // reading the old size then would collapse in two steps once that report arrives.
  const contentHeight = value.length > 0 ? contentSize.height : 0;
  const rowWidth = useSharedValue(0);
  const editorX = useSharedValue(0);
  const editorWidth = useSharedValue(0);
  const inset =
    Platform.OS === "android" ? COLLAPSED_EDITOR_DEFAULT_INSET : collapsedEditorInset(text);
  // Android EditText applies system fontScale (COMPLEX_UNIT_SP) while resolveComposerTextRole
  // returns unscaled dp metrics; scale the line-height thresholds to match One UI Font Size.
  const effectiveLineHeight =
    Platform.OS === "android" ? text.lineHeight * Math.max(1, fontScale) : text.lineHeight;
  const minimum = Math.max(INLINE_EDITOR_HEIGHT, Math.ceil(effectiveLineHeight) + 2 * inset);
  const height = Math.max(
    minimum,
    Math.min(effectiveLineHeight * 4 + 2 * inset, contentHeight + 2 * inset),
  );
  // A line that fits the expanded editor may still overflow its compact slot. Compare its measured
  // width with the width the compact editor wraps at, so widening cannot trigger a collapse loop.
  // The slack in that width can expand a line a few points early; it never loops.
  const compactWrapWidth = compactEditorWrapWidth(compactRow);
  // A newline is a second line before the native editor reports it, which under load arrives a
  // JS turn after the value.
  const isExpanded =
    options?.forceExpanded === true ||
    (value.length > 0 &&
      (value.includes("\n") ||
        contentHeight > effectiveLineHeight * 1.5 ||
        (compactWrapWidth !== null && contentSize.width > compactWrapWidth)));
  // The editor rises out of the toolbar row inside its compact slot; only once it has left the
  // row does it widen and the model label expand, so text never draws over the row's controls.
  // Collapsing narrows it first, then lowers it back into the slot.
  const [hasRisen, setHasRisen] = useState(false);
  if (!isExpanded && hasRisen) setHasRisen(false);
  const isWide = isExpanded && (Platform.OS === "android" || hasRisen);
  // Only the latest animation may finish the rise: a collapse and re-expand can leave an older
  // completion queued.
  const riseGeneration = useRef(0);
  const finishRise = useEffectEvent((generation: number) => {
    if (generation === riseGeneration.current) setHasRisen(true);
  });
  const compactRowHeight = Math.max(44, minimum);
  const animatedHeight = useSharedValue(height);
  const surfaceHeight = useSharedValue(compactRowHeight);
  const targetSurfaceHeight = isExpanded ? height + 52 : compactRowHeight;
  const expansion = useSharedValue(0);
  // A new line typed into the expanded editor shows at once, including the first wrap while the
  // editor still rises at its compact width. The iOS editor does not scroll below four lines, so a
  // delayed or eased growth hides the wrapped line and its caret below the clipped edge while
  // typing, most visibly as a CJK syllable lands on the next line. The pill eases up around a
  // rising editor; its clipped top edge passes over the first line, never the line being typed.
  const editorGrowsInPlace = useEffectEvent(
    (next: number, previous: number) => isExpanded && next > previous + 0.5,
  );
  const surfaceGrowsInPlace = useEffectEvent(
    (next: number, previous: number) => isWide && next > previous + 0.5,
  );
  // A rising editor keeps its compact width, so its measured height is final for that phase: there
  // is no wrap to wait for, and waiting two frames on a busy JS thread stalls the rise.
  const isRising = useEffectEvent(() => isExpanded && !isWide);
  const previousHeight = useRef(height);
  const previousSurfaceHeight = useRef(targetSurfaceHeight);
  // Each value is retimed only when its own destination changes: restarting one that is still on
  // its way starts its easing again from rest, which shows as a hitch.
  useLayoutEffect(() => {
    const grows = editorGrowsInPlace(height, previousHeight.current);
    previousHeight.current = height;
    if (Platform.OS === "android" || grows) {
      animatedHeight.set(height);
      return;
    }
    const ease = () => animatedHeight.set(withTiming(height, TIMING));
    if (isRising()) {
      ease();
      return;
    }
    return afterWrapResolves(ease);
  }, [animatedHeight, height]);
  useLayoutEffect(() => {
    const grows = surfaceGrowsInPlace(targetSurfaceHeight, previousSurfaceHeight.current);
    previousSurfaceHeight.current = targetSurfaceHeight;
    if (Platform.OS === "android" || grows) {
      surfaceHeight.set(targetSurfaceHeight);
      return;
    }
    const ease = () => surfaceHeight.set(withTiming(targetSurfaceHeight, TIMING));
    if (isRising()) {
      ease();
      return;
    }
    return afterWrapResolves(ease);
  }, [surfaceHeight, targetSurfaceHeight]);
  useLayoutEffect(() => {
    if (Platform.OS === "android") {
      expansion.set(Number(isExpanded));
      return;
    }
    riseGeneration.current += 1;
    const generation = riseGeneration.current;
    const move = () =>
      expansion.set(
        withTiming(Number(isExpanded), TIMING, (finished) => {
          if (finished && isExpanded) runOnJS(finishRise)(generation);
        }),
      );
    // Collapsing narrows the editor first, so lowering it waits for that wrap; rising does not.
    if (isExpanded) {
      move();
      return;
    }
    return afterWrapResolves(move);
  }, [expansion, isExpanded]);
  const containerStyle = useAnimatedStyle(() => ({
    height: surfaceHeight.value,
  }));
  const isRTL = I18nManager.isRTL;
  const editorStyle = useAnimatedStyle(() => ({
    position: "absolute",
    overflow: "hidden",
    opacity: isWide || editorWidth.value > 0 ? 1 : 0,
    height: animatedHeight.value,
    ...(isWide
      ? { left: 14, right: 14 }
      : compactEditorInsets({
          slotX: editorX.value,
          slotWidth: editorWidth.value,
          rowWidth: rowWidth.value,
          isRTL,
        })),
    bottom:
      (compactRowHeight - minimum) / 2 + expansion.value * (52 - (compactRowHeight - minimum) / 2),
  }));
  return {
    isExpanded,
    /** The expanded toolbar layout: the editor spans the surface and the model label shows. */
    isWide,
    containerStyle,
    editorStyle,
    onRowLayout: (event: { nativeEvent: { layout: { width: number } } }) => {
      const { width } = event.nativeEvent.layout;
      rowWidth.set(width);
      setCompactRow((row) => (row.rowWidth === width ? row : { ...row, rowWidth: width }));
    },
    onEditorLayout: (event: { nativeEvent: { layout: { x: number; width: number } } }) => {
      // The expanded toolbar gives this slot to the model control. Keep the
      // compact geometry for the return transition, rather than recording zero.
      if (!isWide) {
        const { x, width } = event.nativeEvent.layout;
        editorX.set(x);
        editorWidth.set(width);
        setCompactRow((row) =>
          row.slotX === x && row.slotWidth === width ? row : { ...row, slotX: x, slotWidth: width },
        );
      }
    },
    editorProps: {
      singleLineCentered: !isExpanded,
      scrollEnabled: Platform.OS === "android" || contentHeight >= effectiveLineHeight * 4,
      contentInsetVertical: inset,
      onContentSizeChange: (size: { width: number; height: number }) => {
        // Only the height and which side of the compact wrap width the line is on change the
        // layout. Typing a glyph changes the width every keystroke; re-rendering the composer for
        // it would double its renders while typing, which a busy JS thread feels first.
        const previous = appliedContentSize.current;
        if (
          previous.height === size.height &&
          (compactWrapWidth === null ||
            previous.width > compactWrapWidth === size.width > compactWrapWidth)
        ) {
          return;
        }
        appliedContentSize.current = size;
        setContentSize(size);
      },
      style: { flex: 1 },
    },
  };
}
