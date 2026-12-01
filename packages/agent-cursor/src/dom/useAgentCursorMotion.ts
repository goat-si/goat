// DOM cursor motion controller: plans smooth compositor-driven glides from cursorSpec.json,
// leans the arrow along the path, breathes while thinking (bounded iterations), and floats briefly
// at rest before parking completely to zero paint.
import { useEffect, useRef, useState } from "react";
import type { AgentCursorPhase } from "@goat2/contracts-rs";
import { planMove, type Pt, type Trajectory } from "../motion/index.ts";
import { leanAt } from "../lean.ts";
import { cursorMotion, cursorSpec } from "../spec.ts";

/** Keyframes per second of glide: the Web Animation interpolates between them on the compositor. */
const KEYFRAMES_PER_SECOND = 60;
/** Shorter moves jump straight there so a repeated point never replays a glide. */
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

/** Rotate keyframes for the arrow's lean over the same glide (upright at both ends). */
export function leanKeyframes(trajectory: Trajectory): Keyframe[] {
  const duration = trajectory.duration();
  const steps = Math.max(2, Math.ceil(duration * KEYFRAMES_PER_SECOND));
  return Array.from({ length: steps + 1 }, (_, index) => {
    const t = (duration * index) / steps;
    return { transform: `rotate(${(leanAt(trajectory, t) * 180) / Math.PI}deg)`, offset: index / steps };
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
 * Glides the mark to its point, leans the arrow on the way, breathes the halo while thinking,
 * and applies a bounded idle float during resting that parks to zero paint after parkAfterMs.
 * A new point while gliding replans from where the mark is now. Under reduced motion the body
 * fades in instead, on a child so the phase opacity on the mark is never exceeded.
 */
export function useAgentCursorMotion(
  point: Pt | null,
  seed: string,
  phase: AgentCursorPhase,
  reducedMotion: boolean,
) {
  const element = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const floatBody = useRef<HTMLDivElement>(null);
  const arrow = useRef<SVGSVGElement>(null);
  const halo = useRef<HTMLSpanElement>(null);
  const flight = useRef<Flight | null>(null);
  const at = useRef<Pt | null>(null);
  const x = point?.x;
  const y = point?.y;
  const drawable = point !== null;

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
    if (arrow.current) cancelAll(arrow.current);
    if (body.current) cancelAll(body.current);
    node.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    at.current = target;
    flight.current = null;
    if (from === null) return; // first point: place, do not glide in from nowhere
    if (Math.hypot(target.x - from.x, target.y - from.y) < MIN_GLIDE_PX) return;
    if (reducedMotion) {
      const fadeMs = cursorSpec.reducedMotion.fadeMs;
      const fade = body.current
        ? animate(body.current, [{ opacity: 0 }, { opacity: 1 }], { duration: fadeMs })
        : null;
      return () => fade?.cancel();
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
    if (arrow.current) {
      animate(arrow.current, leanKeyframes(trajectory), {
        duration: trajectory.duration() * 1000,
        easing: "linear",
      });
    }
    flight.current = { trajectory, startedAt: now };
    const leaning = arrow.current;
    return () => {
      cancelAll(node);
      if (leaning) cancelAll(leaning);
    };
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
  }, [phase, seed, reducedMotion, drawable]);

  useEffect(() => {
    const node = floatBody.current;
    if (node === null) return;
    cancelAll(node);
    if (phase !== "resting" || reducedMotion || !drawable) return;
    const f = cursorSpec.float;
    const iterations = f.parkAfterMs / f.periodMs;
    if (!(iterations > 0) || !Number.isFinite(iterations)) return;
    const animation = animate(
      node,
      [
        { transform: "translate3d(0px, 0px, 0) rotate(0deg)" },
        { transform: `translate3d(${f.swayPt}px, ${-f.bobPt}px, 0) rotate(${f.tiltDeg}deg)` },
        { transform: "translate3d(0px, 0px, 0) rotate(0deg)" },
        { transform: `translate3d(${-f.swayPt}px, ${f.bobPt}px, 0) rotate(${-f.tiltDeg}deg)` },
        { transform: "translate3d(0px, 0px, 0) rotate(0deg)" },
      ],
      { duration: f.periodMs, iterations, easing: "ease-in-out" },
    );
    return () => animation?.cancel();
  }, [phase, seed, reducedMotion, drawable]);

  return { element, body, floatBody, arrow, halo };
}
