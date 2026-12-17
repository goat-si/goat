// The presence orb: one monochrome ink disc with a lighter inner form, the same object on web and mobile. Its pose
// follows a damped spring (orbMotion.ts): the person's voice opens a halo around a nearly still disc, GOAT's voice
// moves the disc itself, a barge-in contracts it, and a state change glides to the new pose instead of snapping.
// The frame loop runs only while audio moves or the pose is still settling; in silence a cheap 120 ms check wakes it
// when sound returns. The transient states turn a ring with a CSS transform, on the compositor, and each has its own
// ring (arc, two arcs, dots, dashes). Reduced motion (the OS setting or GOAT's own) draws every state still.
// Colors come from the theme tokens at mount and on a theme change.
import "./liveVoiceOrb.css";
import { useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { isDocumentReducedMotion } from "../motion/motionClock.ts";
import { sampleLiveVoiceAudioLevels } from "./liveVoiceAudioMeter.ts";
import { LiveIcon } from "./liveVoiceIcons.tsx";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";
import { ORB_SPRING_REST, ORB_SPRING_SPEECH, orbPoseTarget, springSettled, stepSpring, type OrbPose, type SpringState } from "./orbMotion.ts";

export interface LiveVoiceOrbCanvasProps {
  readonly visualState: LiveVoiceOrbVisualState;
  readonly muted: boolean;
  readonly size: number;
}

/** Below this level for 450 ms the loop stops; the wake check restarts it. */
const SILENCE_LEVEL = 0.02;
const SILENCE_STOP_MS = 450;
const WAKE_CHECK_MS = 120;
/** While no frame loop runs (rest, reduced motion), the meter is still read this often, so its speech latch lets go. */
const METER_FRESH_MS = 200;
/** The halo ring's outer edge at full voice, as a fraction of the resting radius. */
const HALO_REACH = 0.08;

const RING_STATES: ReadonlySet<LiveVoiceOrbVisualState> = new Set(["connecting", "thinking", "working", "reconnecting", "switching"]);
const AUDIBLE: ReadonlySet<LiveVoiceOrbVisualState> = new Set(["user_speaking", "assistant_speaking"]);

function drawOrb(ctx: CanvasRenderingContext2D, size: number, pose: OrbPose, ink: string, inner: string): void {
  const c = size / 2;
  // The resting radius leaves room for the largest disc (1.08) and the halo's reach.
  const rest = size / 2 / 1.08;
  const radius = rest * Math.max(0.5, Math.min(1.08, pose.scale));
  ctx.clearRect(0, 0, size, size);
  const halo = Math.max(0, Math.min(1, pose.halo));
  if (halo > 0.01) {
    ctx.globalAlpha = 0.12 + 0.2 * halo;
    ctx.strokeStyle = ink;
    ctx.lineWidth = Math.max(1, size / 48);
    ctx.beginPath();
    ctx.arc(c, c, Math.min(size / 2 - ctx.lineWidth / 2, radius + rest * (0.03 + HALO_REACH * halo)), 0, Math.PI * 2);
    ctx.stroke();
  }
  ctx.globalAlpha = 1;
  ctx.fillStyle = ink;
  ctx.beginPath();
  ctx.arc(c, c, radius, 0, Math.PI * 2);
  ctx.fill();
  ctx.fillStyle = inner;
  ctx.globalAlpha = 0.16;
  ctx.beginPath();
  ctx.arc(c, c, radius * 0.64, 0, Math.PI * 2);
  ctx.fill();
  ctx.globalAlpha = 0.22;
  ctx.beginPath();
  ctx.arc(c, c, radius * Math.max(0.1, Math.min(0.6, pose.inner)), 0, Math.PI * 2);
  ctx.fill();
  ctx.globalAlpha = 1;
}

export function LiveVoiceOrbCanvas({ visualState, muted, size }: LiveVoiceOrbCanvasProps) {
  const stateRef = useLatestRef({ visualState, muted, size });
  const controllerRef = useRef<{ sync: () => void } | null>(null);

  // Stable mount-once ref callback: a parent re-render (1 Hz clock, transcript) never restarts the canvas.
  const [attachCanvas] = useState(() => (canvas: HTMLCanvasElement | null) => {
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const mediaQuery = typeof window.matchMedia === "function" ? window.matchMedia("(prefers-reduced-motion: reduce)") : null;
    let ink = "";
    let inner = "";
    const readTokens = () => {
      const style = getComputedStyle(canvas);
      ink = style.getPropertyValue("--fg-primary").trim() || style.color;
      inner = style.getPropertyValue("--fg-on-primary").trim() || style.backgroundColor;
    };
    let applied = 0;
    const fit = (target: number) => {
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      const pixels = Math.round(target * dpr);
      if (pixels === applied) return;
      applied = pixels;
      canvas.width = pixels;
      canvas.height = pixels;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };
    let rafId: number | null = null;
    let wakeId: ReturnType<typeof setTimeout> | null = null;
    let freshId: ReturnType<typeof setTimeout> | null = null;
    let lastFrameMs: number | null = null;
    let quietSinceMs: number | null = null;
    const first = orbPoseTarget(stateRef.current.visualState, sampleLiveVoiceAudioLevels(stateRef.current.muted));
    let scale: SpringState = { value: first.scale, velocity: 0 };
    let halo: SpringState = { value: first.halo, velocity: 0 };
    let innerForm: SpringState = { value: first.inner, velocity: 0 };

    const still = () => document.visibilityState !== "visible" || isDocumentReducedMotion();
    const audible = () => AUDIBLE.has(stateRef.current.visualState);
    const targetNow = (nowMs?: number) => {
      const cur = stateRef.current;
      return orbPoseTarget(cur.visualState, sampleLiveVoiceAudioLevels(cur.muted, nowMs), still());
    };
    const paint = () => {
      fit(stateRef.current.size);
      drawOrb(ctx, stateRef.current.size, { scale: scale.value, halo: halo.value, inner: innerForm.value }, ink, inner);
    };
    const snapTo = (pose: OrbPose) => {
      scale = { value: pose.scale, velocity: 0 };
      halo = { value: pose.halo, velocity: 0 };
      innerForm = { value: pose.inner, velocity: 0 };
      paint();
    };
    const settledAt = (pose: OrbPose) => springSettled(scale, pose.scale) && springSettled(halo, pose.halo) && springSettled(innerForm, pose.inner);
    const stopLoop = () => {
      if (rafId !== null) cancelAnimationFrame(rafId);
      rafId = null;
      lastFrameMs = null;
      quietSinceMs = null;
    };
    const stopWake = () => {
      if (wakeId !== null) clearTimeout(wakeId);
      wakeId = null;
    };
    const startLoop = () => {
      stopWake();
      if (rafId === null) rafId = requestAnimationFrame(frame);
    };
    // Silence in an audible state: check the meter now and then instead of drawing frames; sound restarts the loop.
    const scheduleWake = () => {
      if (wakeId !== null) return;
      wakeId = setTimeout(() => {
        wakeId = null;
        if (!audible() || still()) return;
        const levels = sampleLiveVoiceAudioLevels(stateRef.current.muted);
        const level = stateRef.current.visualState === "user_speaking" ? levels.inputLevel : levels.outputLevel;
        if (level >= SILENCE_LEVEL) startLoop();
        else scheduleWake();
      }, WAKE_CHECK_MS);
    };
    // Keeps the shared meter (and its "hearing you" latch) current while this orb draws no frames; drawing stays off.
    const keepMeterFresh = () => {
      freshId = setTimeout(() => {
        if (rafId === null && document.visibilityState === "visible") sampleLiveVoiceAudioLevels(stateRef.current.muted);
        keepMeterFresh();
      }, METER_FRESH_MS);
    };
    function frame(nowMs: number) {
      rafId = null;
      if (still()) {
        snapTo(targetNow(nowMs));
        return;
      }
      const dt = lastFrameMs === null ? 16 : nowMs - lastFrameMs;
      lastFrameMs = nowMs;
      const target = targetNow(nowMs);
      const speaking = audible();
      const spring = speaking ? ORB_SPRING_SPEECH : ORB_SPRING_REST;
      scale = stepSpring(scale, target.scale, dt, spring);
      halo = stepSpring(halo, target.halo, dt, spring);
      innerForm = stepSpring(innerForm, target.inner, dt, spring);
      paint();
      const settled = settledAt(target);
      if (speaking) {
        const levels = sampleLiveVoiceAudioLevels(stateRef.current.muted, nowMs);
        const level = stateRef.current.visualState === "user_speaking" ? levels.inputLevel : levels.outputLevel;
        quietSinceMs = level >= SILENCE_LEVEL ? null : (quietSinceMs ?? nowMs);
        // Nothing to follow for 450 ms and the pose is at rest: stop drawing and wait for sound.
        if (quietSinceMs !== null && nowMs - quietSinceMs >= SILENCE_STOP_MS && settled) {
          stopLoop();
          scheduleWake();
          return;
        }
      } else if (settled) {
        stopLoop();
        return;
      }
      rafId = requestAnimationFrame(frame);
    }
    const sync = () => {
      if (still()) {
        stopLoop();
        stopWake();
        snapTo(targetNow());
        return;
      }
      if (!audible()) stopWake();
      // A re-render that changes nothing for the orb (a transcript delta, the clock) never wakes the loop; only a pose
      // still to reach does. In an audible state at rest the cheap wake check keeps listening for sound.
      if (rafId === null && settledAt(targetNow())) {
        if (audible()) scheduleWake();
        return;
      }
      startLoop();
    };
    const onTheme = () => {
      readTokens();
      sync();
      if (rafId === null) paint();
    };
    readTokens();
    controllerRef.current = { sync };
    paint();
    sync();
    keepMeterFresh();
    const themeObserver = typeof MutationObserver === "undefined" ? null : new MutationObserver(onTheme);
    themeObserver?.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "style", "data-theme", "data-reduced-motion"] });
    document.addEventListener("visibilitychange", sync);
    mediaQuery?.addEventListener?.("change", sync);
    return () => {
      controllerRef.current = null;
      stopLoop();
      stopWake();
      if (freshId !== null) clearTimeout(freshId);
      themeObserver?.disconnect();
      document.removeEventListener("visibilitychange", sync);
      mediaQuery?.removeEventListener?.("change", sync);
    };
  });

  // Post-commit sync (no cleanup returned): a new visual state, mute or size moves the pose or restarts the loop. The
  // key remounts this marker on each change, so the callback runs again even where React Compiler keeps one identity
  // for it (an unchanged identity is never re-attached, and the orb then ignored every state change after mount).
  const syncVisualProps = (node: HTMLSpanElement | null) => {
    if (node) controllerRef.current?.sync();
  };

  const glyph = visualState === "error" || visualState === "setup_needed" ? "alert" : muted || visualState === "muted" ? "micOff" : null;
  const ring = RING_STATES.has(visualState);
  return (
    <span
      className="goat2-live-orb"
      data-live-orb=""
      data-orb-state={visualState}
      data-orb-ring={ring ? visualState : undefined}
      data-orb-dim={visualState === "muted" || visualState === "ended" || visualState === "reconnecting" ? "" : undefined}
      style={{ width: size, height: size }}
      aria-hidden="true"
    >
      <span key={visualState + ":" + String(muted) + ":" + String(size)} ref={syncVisualProps} hidden />
      <canvas ref={attachCanvas} width={size} height={size} style={{ width: size, height: size }} data-live-orb-canvas="" />
      {ring ? (
        <svg className="goat2-live-orb-ring" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round">
          {visualState === "working" ? (
            <>
              <path d="M12 1.5a10.5 10.5 0 0 1 9.1 5.25" />
              <path d="M12 22.5a10.5 10.5 0 0 1-9.1-5.25" />
            </>
          ) : visualState === "thinking" || visualState === "reconnecting" ? (
            <circle cx="12" cy="12" r="10.5" pathLength="24" />
          ) : (
            <path d="M12 1.5a10.5 10.5 0 0 1 10.5 10.5" />
          )}
          <circle className="goat2-live-orb-ring-still" cx="12" cy="12" r="10.5" pathLength="24" />
        </svg>
      ) : null}
      {glyph && size >= 24 ? (
        <span className="goat2-live-orb-glyph">
          <LiveIcon name={glyph} size={Math.max(12, Math.round(size * 0.42))} />
        </span>
      ) : null}
    </span>
  );
}
