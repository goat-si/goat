import "./motion.css";
import { MOTION_TOKENS } from "@goat2/client/motion";
import { useEffect, useState, type ReactNode, type TransitionEvent } from "react";
import { isDocumentReducedMotion } from "./motionClock.ts";

const FALLBACK_UNMOUNT_MS = MOTION_TOKENS.durations.disclosureMs + 60;

export interface DisclosureFoldProps {
  readonly open: boolean;
  readonly children: ReactNode | (() => ReactNode);
  readonly unmountOnClose?: boolean | undefined;
  readonly instant?: boolean | undefined;
  readonly resetKey?: string | number | undefined;
  readonly className?: string | undefined;
  readonly id?: string | undefined;
}

interface FoldPhase {
  readonly open: boolean;
  readonly resetKey: string | number | undefined;
  readonly closing: boolean;
}

/**
 * Compositor-friendly 0fr <-> 1fr disclosure fold. Never reads scrollHeight or installs a
 * ResizeObserver. Lazy-mounts children while open/closing, marks closing panels inert immediately,
 * and unmounts cleanly on transitionend (or immediately under reduced motion / instant mode).
 */
export function DisclosureFold({
  open,
  children,
  unmountOnClose = true,
  instant = false,
  resetKey,
  className,
  id,
}: DisclosureFoldProps) {
  const [phase, setPhase] = useState<FoldPhase>(() => ({
    open,
    resetKey,
    closing: false,
  }));

  if (phase.resetKey !== resetKey) {
    setPhase({ open, resetKey, closing: false });
  } else if (phase.open !== open) {
    const immediateClose = !open && (instant || !unmountOnClose || isDocumentReducedMotion());
    setPhase({
      open,
      resetKey,
      closing: !open && !immediateClose,
    });
  }

  const isClosing = phase.closing && !open;

  // oxlint-disable-next-line goat/react-effect-budget -- safety timer guarantees deferred unmount completes if CSS transitions are skipped or interrupted
  useEffect(() => {
    if (!isClosing) return;
    if (instant || isDocumentReducedMotion()) {
      setPhase((current) => (current.closing ? { ...current, closing: false } : current));
      return;
    }
    const timer = window.setTimeout(() => {
      setPhase((current) => (current.closing ? { ...current, closing: false } : current));
    }, FALLBACK_UNMOUNT_MS);
    return () => window.clearTimeout(timer);
  }, [isClosing, instant]);

  const shouldRenderBody = !unmountOnClose || open || isClosing;
  const handleTransitionEnd = (event: TransitionEvent<HTMLDivElement>) => {
    if (
      !isClosing ||
      event.target !== event.currentTarget ||
      event.propertyName !== "grid-template-rows"
    ) {
      return;
    }
    setPhase((current) => (current.closing ? { ...current, closing: false } : current));
  };

  const attachInert = (node: HTMLDivElement | null) => {
    if (!node) return;
    if (open) {
      node.removeAttribute("inert");
    } else {
      node.setAttribute("inert", "");
    }
  };

  return (
    <div
      id={id}
      ref={attachInert}
      data-goat-disclosure={open ? "open" : "closed"}
      data-goat-disclosure-instant={instant ? "true" : undefined}
      aria-hidden={open ? undefined : true}
      className={className}
      onTransitionEnd={handleTransitionEnd}
    >
      <div data-goat-disclosure-body="">
        {shouldRenderBody ? (typeof children === "function" ? children() : children) : null}
      </div>
    </div>
  );
}
