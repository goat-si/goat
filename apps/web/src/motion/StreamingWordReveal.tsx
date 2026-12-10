import "./motion.css";
import {
  MOTION_TOKENS,
  createStreamingTextReveal,
  type StreamingTextRevealSnapshot,
  type TextRevealRange,
} from "@goat2/client/motion";
import { useEffect, useRef, useState } from "react";
import { isDocumentReducedMotion } from "./motionClock.ts";

export interface StreamingWordRevealProps {
  readonly text: string;
  readonly active?: boolean | undefined;
  readonly className?: string | undefined;
  readonly onSelectionHoldChange?: ((held: boolean) => void) | undefined;
}

function readSelectionRangeWithin(root: HTMLElement | null): TextRevealRange | null {
  if (!root || typeof window === "undefined") return null;
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return null;
  const prefix = document.createRange();
  prefix.selectNodeContents(root);
  prefix.setEnd(range.startContainer, range.startOffset);
  const start = prefix.toString().length;
  const end = start + range.toString().length;
  return end > start ? { start, end } : null;
}

/**
 * Renders live streaming plain text with one-shot opacity fades on newly appended Latin words and
 * CJK characters while keeping already-settled text as plain text nodes, protecting active drag
 * selections, and degrading automatically under reduced motion or sustained slow frames.
 */
export function StreamingWordReveal({
  text,
  active = false,
  className,
  onSelectionHoldChange,
}: StreamingWordRevealProps) {
  const containerRef = useRef<HTMLSpanElement | null>(null);
  const [controller] = useState(() => createStreamingTextReveal());
  const heldRef = useRef(false);
  const [held, setHeld] = useState(false);
  const seededRef = useRef(false);
  const [selectionEpoch, setSelectionEpoch] = useState(0);
  const [view, setView] = useState<{
    readonly text: string;
    readonly snapshot: StreamingTextRevealSnapshot;
  }>(() => ({
    text,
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
    setView({ text, snapshot: next });

    if (next.drawsWhole) return;
    const settleTimer = window.setTimeout(() => {
      if (heldRef.current) return;
      const settleNow =
        typeof performance === "undefined"
          ? nowMs + MOTION_TOKENS.governance.wordFadeWindowMs + 16
          : performance.now();
      setView({
        text,
        snapshot: controller.snapshot(text, settleNow, isDocumentReducedMotion()),
      });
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

  if (
    (!active && !held) ||
    (view.text !== text && !held) ||
    view.snapshot.drawsWhole ||
    view.snapshot.segments.length <= 1
  ) {
    return (
      <span ref={containerRef} className={className}>
        {held ? view.text : text}
      </span>
    );
  }

  const segments = view.snapshot.segments;
  const wordStart = Math.max(0, segments.length - 64);
  const prefix = segments.slice(0, wordStart).map((segment) => segment.text).join("");
  return (
    <span ref={containerRef} className={className}>
      {prefix}
      {segments.slice(wordStart).map((segment) =>
        segment.kind === "plain" ? (
          segment.text
        ) : (
          <span key={segment.offset} data-goat-reveal-word="">
            {segment.text}
          </span>
        ),
      )}
    </span>
  );
}
