// DOM cursor motion: GOAT 1's glide as the macOS helper plays it (Overlay.swift:256-306 @ 916b5ccc1b2): a move
// reported while moving or acting glides from where the mark is on a minimum-jerk curve; a move while the last glide is
// still in flight retargets with a 600 ms critically damped spring from the mark's place; any other move jumps. Under
// reduced motion nothing glides and the body fades in from 0.3 over 100 ms. The think ring pulses 4 times, never under
// reduced motion. Every value comes from cursorSpec.json.
import { useEffect, useRef, useState } from "react";
import type { AgentCursorPhase } from "@goat2/contracts-rs";
import { cursorTravelMs, minimumJerkSample, springRetargetSample, type CursorPoint } from "../glide.ts";
import { cursorSpec } from "../spec.ts";

interface Flight {
  readonly from: CursorPoint;
  readonly to: CursorPoint;
  readonly startedAt: number;
  readonly durationMs: number;
  readonly retarget: boolean;
}

const motion = cursorSpec.motion;
const STEPS = motion.keyframeSteps;

/** Where a flight has the mark after elapsedMs (the helper reads its presentation layer here). */
function flightAt(flight: Flight, elapsedMs: number): CursorPoint {
  const s = flight.retarget
    ? springRetargetSample({ ...flight.from, vx: 0, vy: 0 }, flight.to, elapsedMs)
    : minimumJerkSample(flight.from, flight.to, elapsedMs, flight.durationMs);
  return { x: s.x, y: s.y };
}

/** Translate keyframes for a flight: STEPS + 1 samples played linearly (CAKeyframeAnimation .linear). */
export function flightKeyframes(flight: Flight): Keyframe[] {
  return Array.from({ length: STEPS + 1 }, (_, index) => {
    const p = flightAt(flight, (flight.durationMs * index) / STEPS);
    return { transform: `translate3d(${p.x}px, ${p.y}px, 0)`, offset: index / STEPS };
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

export function useAgentCursorMotion(
  point: CursorPoint | null,
  seed: string,
  phase: AgentCursorPhase,
  reducedMotion: boolean,
) {
  const element = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const think = useRef<HTMLSpanElement>(null);
  const flight = useRef<Flight | null>(null);
  /** The settled point while the mark shows (the helper's settledPoint); null while hidden. */
  const settled = useRef<CursorPoint | null>(null);
  const x = point?.x;
  const y = point?.y;
  const drawable = point !== null;
  const glides = motion.glidePhases.includes(phase);

  useEffect(() => {
    if (!drawable) {
      flight.current = null;
      settled.current = null;
    }
  }, [drawable]);

  useEffect(() => {
    const node = element.current;
    if (node === null || x === undefined || y === undefined) return;
    const target = { x, y };
    const now = performance.now();
    const previous = flight.current;
    const elapsed = previous === null ? 0 : now - previous.startedAt;
    const inFlight = previous !== null && elapsed < previous.durationMs;
    const from = inFlight ? flightAt(previous, elapsed) : settled.current;
    const wasVisible = settled.current !== null;
    cancelAll(node);
    if (body.current) cancelAll(body.current);
    node.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    settled.current = target;
    flight.current = null;
    if (reducedMotion) {
      const moved = from === null || from.x !== target.x || from.y !== target.y;
      if (!wasVisible || moved) {
        const fade = body.current
          ? animate(body.current, [{ opacity: cursorSpec.reducedMotion.fadeFromOpacity }, { opacity: 1 }], {
              duration: cursorSpec.reducedMotion.fadeMs,
            })
          : null;
        return () => fade?.cancel();
      }
      return;
    }
    if (from === null || !glides) return; // first point places; a move while thinking or resting jumps
    if (Math.hypot(target.x - from.x, target.y - from.y) < motion.minGlidePx) return;
    const next: Flight = inFlight
      ? { from, to: target, startedAt: now, durationMs: motion.retargetMs, retarget: true }
      : { from, to: target, startedAt: now, durationMs: cursorTravelMs(from, target), retarget: false };
    if (next.durationMs <= 0) return;
    animate(node, flightKeyframes(next), { duration: next.durationMs, easing: "linear" });
    flight.current = next;
  }, [x, y, seed, reducedMotion, glides]);

  useEffect(() => {
    const node = think.current;
    if (node === null) return;
    cancelAll(node);
    if (phase !== "thinking" || reducedMotion) return;
    const t = cursorSpec.think;
    const animation = animate(node, [{ opacity: t.opacityFrom }, { opacity: t.opacityTo }, { opacity: t.opacityFrom }], {
      duration: t.periodMs,
      iterations: t.iterations,
    });
    return () => animation?.cancel();
  }, [phase, seed, reducedMotion, drawable]);

  return { element, body, think };
}
