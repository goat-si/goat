import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { useWindowDimensions, type ViewInstance } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

export interface HorizontalSafeAreaInput {
  readonly x: number;
  readonly width: number;
  readonly windowWidth: number;
  readonly insetLeft: number;
  readonly insetRight: number;
}

/**
 * Intersects a header's actual window rect with horizontal display-cutout / safe-area insets.
 * Edge-touching bars get padded away from the cutout; interior split-pane edges and centered
 * sheets receive zero redundant padding.
 */
export function resolveHorizontalSafeAreaPadding(input: HorizontalSafeAreaInput): {
  readonly left: number;
  readonly right: number;
} {
  const width = Math.max(0, input.width);
  const insetLeft = Math.max(0, input.insetLeft);
  const insetRight = Math.max(0, input.insetRight);
  if (width === 0 || (insetLeft === 0 && insetRight === 0)) {
    return { left: 0, right: 0 };
  }
  const leftOverlap = Math.max(0, insetLeft - input.x);
  const rightEdge = input.x + width;
  const safeRightEdge = input.windowWidth - insetRight;
  const rightOverlap = Math.max(0, rightEdge - safeRightEdge);
  const left = Math.min(leftOverlap, width);
  const right = Math.min(rightOverlap, Math.max(0, width - left));
  return { left, right };
}

export function useAndroidHeaderHorizontalInsets(options: {
  readonly edgeTouchingByDefault: boolean;
}) {
  const insets = useSafeAreaInsets();
  const { width: windowWidth } = useWindowDimensions();
  const insetLeft = insets.left;
  const insetRight = insets.right;
  const hasHorizontalInsets = insetLeft > 0 || insetRight > 0;
  const containerRef = useRef<ViewInstance>(null);
  const measureGenerationRef = useRef(0);
  const [resolvedInsets, setResolvedInsets] = useState<{
    readonly left: number;
    readonly right: number;
  } | null>(null);

  const setContainerRef = useCallback((node: ViewInstance | null) => {
    containerRef.current = node;
  }, []);

  const measure = useCallback(() => {
    // Bypass native measurement completely when the window has no horizontal cutouts/insets.
    if (!hasHorizontalInsets) return;
    const node = containerRef.current;
    if (!node || typeof node.measureInWindow !== "function") return;
    const generation = (measureGenerationRef.current += 1);
    node.measureInWindow((x: number, _y: number, width: number) => {
      if (generation !== measureGenerationRef.current) return;
      if (!Number.isFinite(x) || !Number.isFinite(width) || width <= 0) return;
      const next = resolveHorizontalSafeAreaPadding({
        x: Math.round(x),
        width: Math.round(width),
        windowWidth,
        insetLeft,
        insetRight,
      });
      setResolvedInsets((previous) =>
        previous && previous.left === next.left && previous.right === next.right ? previous : next,
      );
    });
  }, [hasHorizontalInsets, windowWidth, insetLeft, insetRight]);

  // oxlint-disable-next-line goat/react-effect-budget -- remeasure window-space overlap when window width or horizontal cutouts change while local pane width stays constant
  useLayoutEffect(() => {
    if (!hasHorizontalInsets) {
      measureGenerationRef.current += 1;
      return;
    }
    measure();
  }, [hasHorizontalInsets, measure]);

  if (!hasHorizontalInsets) {
    return { setContainerRef, measure, left: 0, right: 0 };
  }
  if (resolvedInsets !== null) {
    return { setContainerRef, measure, left: resolvedInsets.left, right: resolvedInsets.right };
  }
  return {
    setContainerRef,
    measure,
    left: options.edgeTouchingByDefault ? insetLeft : 0,
    right: options.edgeTouchingByDefault ? insetRight : 0,
  };
}
