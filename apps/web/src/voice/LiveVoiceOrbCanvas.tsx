// The presence orb: one monochrome ink disc with a lighter inner form, the same object on web and mobile.
// It moves only when audio moves. Listening in silence is a single static draw with no frame loop; the
// transient states (connecting, thinking, working, reconnecting, switching) turn a thin ring with a CSS
// transform, on the compositor. Colors come from the theme tokens at mount and on a theme change.
import "./liveVoiceOrb.css";
import { useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { sampleLiveVoiceAudioLevels } from "./liveVoiceAudioMeter.ts";
import { LiveIcon } from "./liveVoiceIcons.tsx";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";

export interface LiveVoiceOrbCanvasProps {
  readonly visualState: LiveVoiceOrbVisualState;
  readonly muted: boolean;
  readonly size: number;
}

const FRAME_INTERVAL_MS = 1_000 / 30;
const SILENCE_STOP_MS = 400;
const SILENCE_LEVEL = 0.02;

const RING_STATES: ReadonlySet<LiveVoiceOrbVisualState> = new Set(["connecting", "thinking", "working", "reconnecting", "switching"]);

function drawOrb(ctx: CanvasRenderingContext2D, size: number, energy: number, ink: string, inner: string): void {
  const c = size / 2;
  // The disc breathes between 0.92 and 1.08 of its resting radius, which is sized to leave room for the peak.
  const radius = (size / 2 / 1.08) * (0.92 + 0.16 * Math.max(0, Math.min(1, energy)));
  ctx.clearRect(0, 0, size, size);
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
  ctx.arc(c, c, radius * (0.3 + 0.12 * energy), 0, Math.PI * 2);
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
    const reduced = typeof window.matchMedia === "function" ? window.matchMedia("(prefers-reduced-motion: reduce)") : null;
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
    let lastFrameMs = 0;
    let quietSinceMs: number | null = null;
    let energy = 0;

    const level = () => {
      const cur = stateRef.current;
      const levels = sampleLiveVoiceAudioLevels(cur.muted);
      if (cur.visualState === "user_speaking") return levels.inputLevel;
      if (cur.visualState === "assistant_speaking") return levels.outputLevel;
      return 0;
    };
    const drawStatic = () => {
      fit(stateRef.current.size);
      energy = 0;
      drawOrb(ctx, stateRef.current.size, 0.5, ink, inner);
    };
    const stop = () => {
      if (rafId !== null) cancelAnimationFrame(rafId);
      rafId = null;
      quietSinceMs = null;
    };
    const frame = (nowMs: number) => {
      rafId = null;
      const cur = stateRef.current;
      const audible = cur.visualState === "user_speaking" || cur.visualState === "assistant_speaking";
      if (!audible || document.visibilityState !== "visible" || reduced?.matches) {
        drawStatic();
        return;
      }
      if (nowMs - lastFrameMs >= FRAME_INTERVAL_MS) {
        lastFrameMs = nowMs;
        const target = level();
        energy += (target - energy) * 0.3;
        fit(cur.size);
        drawOrb(ctx, cur.size, 0.5 + energy * 0.5, ink, inner);
        if (target < SILENCE_LEVEL) {
          if (quietSinceMs === null) quietSinceMs = nowMs;
          // Nothing to follow for 400 ms: stop the loop. The next state change or clock tick restarts it.
          if (nowMs - quietSinceMs >= SILENCE_STOP_MS) {
            drawStatic();
            quietSinceMs = null;
            return;
          }
        } else {
          quietSinceMs = null;
        }
      }
      rafId = requestAnimationFrame(frame);
    };
    const sync = () => {
      const cur = stateRef.current;
      const audible = cur.visualState === "user_speaking" || cur.visualState === "assistant_speaking";
      if (!audible || document.visibilityState !== "visible" || reduced?.matches) {
        stop();
        drawStatic();
        return;
      }
      if (rafId === null) rafId = requestAnimationFrame(frame);
    };
    const onTheme = () => {
      readTokens();
      sync();
      if (rafId === null) drawStatic();
    };
    readTokens();
    controllerRef.current = { sync };
    sync();
    const themeObserver = typeof MutationObserver === "undefined" ? null : new MutationObserver(onTheme);
    themeObserver?.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "style", "data-theme"] });
    document.addEventListener("visibilitychange", sync);
    reduced?.addEventListener?.("change", sync);
    return () => {
      controllerRef.current = null;
      stop();
      themeObserver?.disconnect();
      document.removeEventListener("visibilitychange", sync);
      reduced?.removeEventListener?.("change", sync);
    };
  });

  // Post-commit sync (no cleanup returned): a new visual state or size redraws or restarts the loop.
  const syncVisualProps = (node: HTMLSpanElement | null) => {
    if (node) controllerRef.current?.sync();
  };

  const glyph = visualState === "error" || visualState === "setup_needed" ? "alert" : muted || visualState === "muted" ? "micOff" : null;
  return (
    <span
      className="goat2-live-orb"
      data-live-orb=""
      data-orb-state={visualState}
      data-orb-ring={RING_STATES.has(visualState) ? "" : undefined}
      data-orb-dim={visualState === "muted" ? "" : undefined}
      style={{ width: size, height: size }}
      aria-hidden="true"
    >
      <span ref={syncVisualProps} hidden />
      <canvas ref={attachCanvas} width={size} height={size} style={{ width: size, height: size }} data-live-orb-canvas="" />
      {RING_STATES.has(visualState) ? (
        <svg className="goat2-live-orb-ring" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round">
          <path d="M12 1.5a10.5 10.5 0 0 1 10.5 10.5" />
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
