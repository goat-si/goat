import "./motion.css";
import {
  MOTION_TOKENS,
  createStreamingTextReveal,
  splitRevealSegments,
  type StreamingTextRevealSnapshot,
  type TextRevealRange,
} from "@goat2/motion";
import { useEffect, useRef, useState } from "react";
import { isDocumentReducedMotion } from "./motionClock.ts";

export interface StreamingWordRevealProps {
  readonly text: string;
  readonly active?: boolean | undefined;
  readonly className?: string | undefined;
  readonly onSelectionHoldChange?: ((held: boolean) => void) | undefined;
}

const OFFSET_ATTRIBUTE = "data-goat-reveal-offset";

/**
 * Offset of a selection boundary inside the revealed text (the HAST text value the paragraph renders). Every text node the reveal renders sits in an element that
 * carries its text offset (the settled prefix, each word span, or the container for plain text), so a boundary in a
 * text node costs one attribute read; only an element boundary (a triple-click) falls back to measuring a Range.
 */
function boundaryOffset(root: HTMLElement, node: Node, offset: number): number | null {
  if (node.nodeType !== Node.TEXT_NODE) return null;
  const holder = node.parentElement;
  if (holder !== root) {
    const base = holder?.parentElement === root ? holder.getAttribute(OFFSET_ATTRIBUTE) : null;
    return base === null || base === undefined ? null : Number(base) + offset;
  }
  // A bare text node: the settled prefix (first child) or plain text right after a word span.
  const previous = node.previousSibling;
  if (previous === null) return offset;
  if (previous instanceof Element) {
    const base = previous.getAttribute(OFFSET_ATTRIBUTE);
    return base === null ? null : Number(base) + (previous.textContent?.length ?? 0) + offset;
  }
  return previous.previousSibling === null ? (previous.textContent?.length ?? 0) + offset : null;
}

function readSelectionRangeWithin(root: HTMLElement | null): TextRevealRange | null {
  if (!root || typeof window === "undefined") return null;
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return null;
  const startOffset = boundaryOffset(root, range.startContainer, range.startOffset);
  const endOffset = boundaryOffset(root, range.endContainer, range.endOffset);
  if (startOffset !== null && endOffset !== null) {
    return endOffset > startOffset ? { start: startOffset, end: endOffset } : null;
  }
  const prefix = document.createRange();
  prefix.selectNodeContents(root);
  prefix.setEnd(range.startContainer, range.startOffset);
  const start = prefix.toString().length;
  const end = start + range.toString().length;
  return end > start ? { start, end } : null;
}

/**
 * Renders live streaming plain text with one-shot opacity fades on newly appended Latin words and CJK grapheme
 * clusters while keeping already-settled text as one plain text node, protecting active drag selections, and
 * degrading automatically under reduced motion or sustained slow frames. A token append never reads the DOM; a
 * selection change reads one offset attribute per boundary.
 */
export function StreamingWordReveal({
  text,
  active: requestedActive = false,
  className,
  onSelectionHoldChange,
}: StreamingWordRevealProps) {
  const containerRef = useRef<HTMLSpanElement | null>(null);
  // Word fades run only where they can be seen: off-screen text and a hidden window render plain text.
  const [onScreen, setOnScreen] = useState(true);
  const active = requestedActive && onScreen;
  const [controller] = useState(() => createStreamingTextReveal());
  const heldRef = useRef(false);
  const [held, setHeld] = useState(false);
  const seededRef = useRef(false);
  const [selectionEpoch, setSelectionEpoch] = useState(0);

  // oxlint-disable-next-line goat/react-effect-budget -- pauses word fades while the streaming text is off-screen or the window is hidden (nothing animates where it cannot be seen)
  useEffect(() => {
    const element = containerRef.current;
    if (!requestedActive || element === null || typeof document === "undefined") return;
    let intersecting = true;
    const update = () => setOnScreen(intersecting && document.visibilityState === "visible");
    const observer =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver((entries) => {
            const last = entries.at(-1);
            if (last === undefined) return;
            intersecting = last.isIntersecting;
            update();
          });
    observer?.observe(element);
    document.addEventListener("visibilitychange", update);
    update();
    return () => {
      observer?.disconnect();
      document.removeEventListener("visibilitychange", update);
    };
  }, [requestedActive]);
  const [view, setView] = useState<{
    readonly text: string;
    readonly snapshot: StreamingTextRevealSnapshot;
    /** True when an active reveal step produced this view (false for plain or reset text). */
    readonly live: boolean;
    /** Highest offset already painted as settled plain text; clusters that grow behind it stay at opacity 1. */
    readonly settledBefore: number;
  }>(() => ({
    text,
    live: false,
    settledBefore: text.length,
    snapshot: {
      fadeFrom: text.length,
      drawsWhole: true,
      segments: text.length === 0 ? [] : [{ kind: "plain", offset: 0, text }],
    },
  }));

  // oxlint-disable-next-line goat/react-effect-budget -- advances word-reveal offsets as streaming chunks arrive and collapses settled spans after the fade window
  useEffect(() => {
    if (heldRef.current) return;
    const reduced = isDocumentReducedMotion();
    if (!active || reduced) {
      controller.reset();
      seededRef.current = false;
      setView({
        text,
        live: false,
        settledBefore: text.length,
        snapshot: {
          fadeFrom: text.length,
          drawsWhole: true,
          segments: text.length === 0 ? [] : [{ kind: "plain", offset: 0, text }],
        },
      });
      return;
    }

    const nowMs = typeof performance === "undefined" ? 0 : performance.now();
    const startMs = nowMs;
    if (!seededRef.current) {
      controller.push(text, nowMs - MOTION_TOKENS.governance.wordFadeWindowMs - 1);
      seededRef.current = true;
    } else {
      controller.push(text, nowMs);
    }
    const next = controller.snapshot(text, nowMs, false);
    const endMs = typeof performance === "undefined" ? nowMs : performance.now();
    controller.recordStepDuration(endMs - startMs);
    setView((prev) => ({
      text,
      snapshot: next,
      live: true,
      settledBefore:
        prev.live && text.startsWith(prev.text)
          ? Math.max(prev.settledBefore, next.fadeFrom)
          : next.fadeFrom,
    }));

    if (next.drawsWhole) return;
    const settleTimer = window.setTimeout(() => {
      if (heldRef.current) return;
      const settleNow =
        typeof performance === "undefined"
          ? nowMs + MOTION_TOKENS.governance.wordFadeWindowMs + 16
          : performance.now();
      const settled = controller.snapshot(text, settleNow, isDocumentReducedMotion());
      setView((prev) => ({
        text,
        snapshot: settled,
        live: true,
        settledBefore:
          prev.live && text.startsWith(prev.text)
            ? Math.max(prev.settledBefore, settled.fadeFrom)
            : settled.fadeFrom,
      }));
    }, MOTION_TOKENS.governance.wordFadeWindowMs + 16);

    return () => window.clearTimeout(settleTimer);
  }, [active, controller, text, selectionEpoch]);

  // oxlint-disable-next-line goat/react-effect-budget -- holds active drag selection offsets while streaming so user text selection never collapses
  useEffect(() => {
    const handleSelectionChange = () => {
      const nextHold = readSelectionRangeWithin(containerRef.current);
      const wasHeld = heldRef.current;
      heldRef.current = nextHold !== null;
      if (wasHeld !== heldRef.current) {
        setHeld(heldRef.current);
        onSelectionHoldChange?.(heldRef.current);
      }
      controller.setHoldRange(nextHold);
      if (nextHold === null && wasHeld) {
        setSelectionEpoch((epoch) => epoch + 1);
      }
    };
    document.addEventListener("selectionchange", handleSelectionChange);
    return () => {
      document.removeEventListener("selectionchange", handleSelectionChange);
      controller.setHoldRange(null);
      heldRef.current = false;
    };
  }, [controller, onSelectionHoldChange]);

  // Text appended since the last reveal step: until the effect takes it in, split it from the last fade
  // start. Word spans that are fading keep their keys and elements (a replaced span restarts its fade at
  // opacity 0, so text streaming every frame never became visible) and the new tail fades in from its
  // first paint instead of flashing in as plain text.
  const appended =
    active &&
    !held &&
    view.live &&
    view.text !== text &&
    text.startsWith(view.text) &&
    !controller.isDegraded() &&
    !isDocumentReducedMotion();
  const segments = appended
    ? splitRevealSegments(
        text,
        view.snapshot.drawsWhole ? view.text.length : view.snapshot.fadeFrom,
        null,
      )
    : view.snapshot.segments;
  if (
    (!active && !held) ||
    (view.text !== text && !held && !appended) ||
    (view.snapshot.drawsWhole && !appended) ||
    segments.length <= 1
  ) {
    return (
      <span ref={containerRef} className={className}>
        {held ? view.text : text}
      </span>
    );
  }

  const wordStart = Math.max(0, segments.length - 64);
  const prefix = segments.slice(0, wordStart).map((segment) => segment.text).join("");
  return (
    <span ref={containerRef} className={className}>
      {prefix}
      {segments.slice(wordStart).map((segment) =>
        segment.kind === "plain" ? (
          segment.text
        ) : (
          <span
            key={segment.offset}
            data-goat-reveal-word=""
            data-goat-reveal-offset={segment.offset}
            data-goat-reveal-settled={segment.offset < view.settledBefore ? "" : undefined}
          >
            {segment.text}
          </span>
        ),
      )}
    </span>
  );
}
