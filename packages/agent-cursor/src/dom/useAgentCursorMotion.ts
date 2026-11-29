// The DOM cursor's motion. Structure lifted from GOAT v1 apps/web/src/components/preview/
// useAgentCursorMotion.ts:16-105 @ 916b5ccc1b2 (reduced-motion query, Web Animations on the committed
// node, cancel on every update, thinking breathe 1200 ms x 4). The glide itself is the goat-cu motion
// (PRD part3/cursor.md 2-1) instead of v1's cursorMotion.ts formula and spring.
import { useEffect, useRef, useState } from "react";
import type { AgentCursorPhase } from "@goat2/contracts-rs";
import { planMove, type Pt, type Trajectory } from "../motion/index.ts";
import { cursorMotion, cursorSpec } from "../spec.ts";

/** Keyframes per second of glide: the Web Animation interpolates between them on the compositor. */
const KEYFRAMES_PER_SECOND = 60;
/** Shorter moves jump straight there (v1 cursorMotion.ts:15), so a repeated point never replays a glide. */
const MIN_GLIDE_PX = 4;

interface Flight {
  readonly trajectory: Trajectory;
  readonly startedAt: number;
}

/** Translate keyframes for a planned glide, sampled by time. */
export function glideKeyframes(trajectory: Trajectory): Keyframe[] {
  const duration = trajectory.duration();
  const steps = Math.max(2, Math.ceil(duration * KEYFRAMES_PER_SECOND));
  return Array.from({ length: steps + 1 }, (_, index) => {
    const s = trajectory.sampleAt((duration * index) / steps);
    return { transform: `translate3d(${s.x}px, ${s.y}px, 0)`, offset: index / steps };
  });
}

export function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = useState(false);
  useEffect(() => {
    const query = window.matchMedia?.("(prefers-reduced-motion: reduce)");
    if (!query) return;
    const update = () => setReduced(query.matches);
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  return reduced;
}

const animate = (node: Element, keyframes: Keyframe[], options: KeyframeAnimationOptions) =>
  typeof node.animate === "function" ? node.animate(keyframes, options) : null;

const cancelAll = (node: Element) => {
  if (typeof node.getAnimations === "function") node.getAnimations().forEach((a) => a.cancel());
};

/**
 * Glides the mark to (left, top) and breathes its halo while thinking. A new point while gliding
 * replans from where the mark is now, with its current heading. Nothing animates at rest.
 */
export function useAgentCursorMotion(
  point: Pt | null,
  seed: string,
  phase: AgentCursorPhase,
  reducedMotion: boolean,
) {
  const element = useRef<HTMLDivElement>(null);
  const halo = useRef<HTMLSpanElement>(null);
  const flight = useRef<Flight | null>(null);
  const at = useRef<Pt | null>(null);
  const x = point?.x;
  const y = point?.y;

  useEffect(() => {
    const node = element.current;
    if (node === null || x === undefined || y === undefined) return;
    const target = { x, y };
    const now = performance.now();
    const previous = flight.current;
    const inFlight = previous !== null && (now - previous.startedAt) / 1000 < previous.trajectory.duration();
    const current = inFlight
      ? previous.trajectory.sampleAt((now - previous.startedAt) / 1000)
      : null;
    const from = current ?? at.current;
    cancelAll(node);
    node.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    at.current = target;
    flight.current = null;
    if (from === null) return; // first point: place, do not glide in from nowhere
    if (Math.hypot(target.x - from.x, target.y - from.y) < MIN_GLIDE_PX) return;
    if (reducedMotion) {
      const fadeMs = cursorSpec.reducedMotion.fadeMs;
      animate(node, [{ opacity: 0 }, { opacity: 1 }], { duration: fadeMs });
      return;
    }
    const trajectory = planMove(cursorMotion, {
      from: { x: from.x, y: from.y },
      to: target,
      seed,
      ...(current ? { fromHeading: current.heading } : {}),
    });
    if (trajectory.duration() <= 0) return;
    animate(node, glideKeyframes(trajectory), {
      duration: trajectory.duration() * 1000,
      easing: "linear",
    });
    flight.current = { trajectory, startedAt: now };
    return () => cancelAll(node);
  }, [x, y, seed, reducedMotion]);

  useEffect(() => {
    const node = halo.current;
    if (node === null) return;
    cancelAll(node);
    if (phase !== "thinking" || reducedMotion) return;
    const b = cursorSpec.phases.thinking.breathe;
    const animation = animate(
      node,
      [
        { opacity: b.opacityFrom, transform: `scale(${b.scaleFrom})` },
        { opacity: b.opacityTo, transform: `scale(${b.scaleTo})` },
        { opacity: b.opacityFrom, transform: `scale(${b.scaleFrom})` },
      ],
      { duration: b.periodMs, iterations: b.iterations },
    );
    return () => animation?.cancel();
  }, [phase, seed, reducedMotion]);

  return { element, halo };
}
