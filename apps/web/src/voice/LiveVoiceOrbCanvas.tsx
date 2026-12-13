// Fluid, audio-reactive 2D Canvas Live Voice Orb — Cycle 2 Tactile Craft Upgrade.
// Original GOAT 2 atmospheric cerulean/pearl fluid sphere (layered silk wave currents, Fresnel glass
// rim, specular highlight, and RMS-driven acoustic ring). Zero idle rAF burn when hidden or reduced-motion.
import { useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { sampleLiveVoiceAudioLevels } from "./liveVoiceAudioMeter.ts";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";

export interface LiveVoiceOrbCanvasProps {
  readonly visualState: LiveVoiceOrbVisualState;
  readonly muted: boolean;
  readonly size: number;
  readonly active?: boolean | undefined;
}

interface OrbPalette {
  readonly skyTop: string;
  readonly skyMid: string;
  readonly skyDeep: string;
  readonly cloudBright: string;
  readonly cloudMid: string;
  readonly cloudDeep: string;
  readonly specular: string;
  readonly rimOuter: string;
  readonly ringStroke: string;
}

function resolveOrbPalette(state: LiveVoiceOrbVisualState, isDark: boolean): OrbPalette {
  if (state === "error") {
    return isDark
      ? {
          skyTop: "#FCA5A5",
          skyMid: "#DC2626",
          skyDeep: "#450A0A",
          cloudBright: "rgba(254, 226, 226, 0.56)",
          cloudMid: "rgba(248, 113, 113, 0.50)",
          cloudDeep: "rgba(127, 29, 29, 0.58)",
          specular: "rgba(255, 245, 245, 0.55)",
          rimOuter: "rgba(252, 165, 165, 0.38)",
          ringStroke: "rgba(248, 113, 113, 0.42)",
        }
      : {
          skyTop: "#FEE2E2",
          skyMid: "#EF4444",
          skyDeep: "#991B1B",
          cloudBright: "rgba(255, 255, 255, 0.72)",
          cloudMid: "rgba(252, 165, 165, 0.58)",
          cloudDeep: "rgba(185, 28, 28, 0.36)",
          specular: "rgba(255, 255, 255, 0.85)",
          rimOuter: "rgba(216, 58, 58, 0.28)",
          ringStroke: "rgba(216, 58, 58, 0.36)",
        };
  }
  if (state === "muted") {
    return isDark
      ? {
          skyTop: "#64748B",
          skyMid: "#334155",
          skyDeep: "#111827",
          cloudBright: "rgba(226, 232, 240, 0.30)",
          cloudMid: "rgba(148, 163, 184, 0.28)",
          cloudDeep: "rgba(30, 41, 59, 0.48)",
          specular: "rgba(248, 250, 252, 0.38)",
          rimOuter: "rgba(226, 232, 240, 0.18)",
          ringStroke: "rgba(148, 163, 184, 0.24)",
        }
      : {
          skyTop: "#F1F5F9",
          skyMid: "#CBD5E1",
          skyDeep: "#64748B",
          cloudBright: "rgba(255, 255, 255, 0.86)",
          cloudMid: "rgba(203, 213, 225, 0.56)",
          cloudDeep: "rgba(100, 116, 139, 0.34)",
          specular: "rgba(255, 255, 255, 0.90)",
          rimOuter: "rgba(15, 23, 42, 0.14)",
          ringStroke: "rgba(100, 116, 139, 0.26)",
        };
  }
  // Luminous atmospheric sky-cerulean sphere harmonized with GOAT 2's --signal-needs palette.
  return isDark
    ? {
        skyTop: "#D8EEFF",
        skyMid: "#2B8CEE",
        skyDeep: "#0A2A5C",
        cloudBright: "rgba(232, 246, 255, 0.76)",
        cloudMid: "rgba(86, 178, 255, 0.64)",
        cloudDeep: "rgba(12, 54, 128, 0.62)",
        specular: "rgba(245, 251, 255, 0.72)",
        rimOuter: "rgba(165, 218, 255, 0.38)",
        ringStroke: "rgba(96, 180, 255, 0.42)",
      }
    : {
        skyTop: "#F0F8FF",
        skyMid: "#4DA6FF",
        skyDeep: "#015BB5",
        cloudBright: "rgba(255, 255, 255, 0.92)",
        cloudMid: "rgba(125, 198, 255, 0.72)",
        cloudDeep: "rgba(1, 86, 179, 0.46)",
        specular: "rgba(255, 255, 255, 0.94)",
        rimOuter: "rgba(1, 105, 204, 0.22)",
        ringStroke: "rgba(1, 105, 204, 0.34)",
      };
}

function drawOrbFrame(
  ctx: CanvasRenderingContext2D,
  size: number,
  t: number,
  state: LiveVoiceOrbVisualState,
  energy: number,
  isDark: boolean,
): void {
  const palette = resolveOrbPalette(state, isDark);
  const cx = size / 2;
  const cy = size / 2;
  const baseRadius = size * 0.41;
  const breath =
    state === "muted" || state === "error"
      ? 0
      : state === "connecting"
        ? Math.sin(t * 2.2) * 0.03
        : state === "thinking"
          ? Math.sin(t * 3.4) * 0.035
          : Math.sin(t * 1.5) * 0.018 + energy * 0.085;
  const r = baseRadius * (1 + breath);

  ctx.clearRect(0, 0, size, size);

  // Delicate outer acoustic ripple ring only when actively hearing or speaking.
  if (
    size >= 64 &&
    (state === "user_speaking" || state === "assistant_speaking" || state === "connecting")
  ) {
    const ringRadius = r + 4 + energy * 10 + Math.sin(t * 2.8) * 1.5;
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, Math.min(size * 0.49, ringRadius), 0, Math.PI * 2);
    ctx.strokeStyle = palette.ringStroke;
    ctx.lineWidth = 1.25;
    ctx.globalAlpha = Math.max(0.18, Math.min(0.65, 0.22 + energy * 0.55));
    ctx.stroke();
    ctx.restore();
  }

  // Soft ambient drop glow for large orb in dark mode (very restrained, zero neon wash).
  if (size >= 64 && state !== "muted" && state !== "error") {
    const glow = ctx.createRadialGradient(cx, cy, r * 0.72, cx, cy, size * 0.495);
    glow.addColorStop(0, palette.cloudMid);
    glow.addColorStop(1, "rgba(0, 0, 0, 0)");
    ctx.save();
    ctx.globalAlpha = isDark ? 0.22 + energy * 0.16 : 0.14 + energy * 0.12;
    ctx.fillStyle = glow;
    ctx.beginPath();
    ctx.arc(cx, cy, size * 0.495, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }

  // Clip interior of sphere
  ctx.save();
  ctx.beginPath();
  ctx.arc(cx, cy, r, 0, Math.PI * 2);
  ctx.clip();

  // 1. Atmospheric horizon base gradient (airy crown -> luminous sky -> deep cobalt nadir)
  const driftY = Math.sin(t * 0.9) * r * 0.12;
  const horizonGrad = ctx.createLinearGradient(cx - r * 0.25, cy - r + driftY, cx + r * 0.25, cy + r);
  horizonGrad.addColorStop(0, palette.skyTop);
  horizonGrad.addColorStop(0.46, palette.skyMid);
  horizonGrad.addColorStop(1, palette.skyDeep);
  ctx.fillStyle = horizonGrad;
  ctx.fillRect(cx - r, cy - r, r * 2, r * 2);

  // 2. Silky flowing cloud currents (4 large soft drifting elliptical eddies)
  const speed =
    state === "muted" || state === "error"
      ? 0.12
      : state === "thinking"
        ? 1.4
        : state === "assistant_speaking"
          ? 1.15 + energy * 0.9
          : state === "user_speaking"
            ? 1.05 + energy * 1.1
            : 0.48;

  const clouds: ReadonlyArray<{
    phase: number;
    speedMul: number;
    rx: number;
    ry: number;
    offset: number;
    color: string;
  }> = [
    { phase: 0.2, speedMul: 0.9, rx: 0.96, ry: 0.64, offset: 0.34, color: palette.cloudBright },
    { phase: 2.1, speedMul: -0.75, rx: 0.88, ry: 0.58, offset: 0.38, color: palette.cloudMid },
    { phase: 4.0, speedMul: 0.62, rx: 0.82, ry: 0.56, offset: 0.32, color: palette.cloudDeep },
    { phase: 5.3, speedMul: -1.05, rx: 0.74, ry: 0.48, offset: 0.28, color: palette.cloudBright },
  ];

  for (let i = 0; i < clouds.length; i += 1) {
    const c = clouds[i];
    if (!c) continue;
    const ang = t * speed * c.speedMul + c.phase;
    const ox = Math.cos(ang) * r * c.offset * (1 + energy * 0.24);
    const oy = Math.sin(ang * 0.85) * r * c.offset * (1 + energy * 0.22);
    const rot = ang * 0.35;
    const cr = r * c.rx * (1 + energy * 0.12);

    ctx.save();
    ctx.translate(cx + ox, cy + oy);
    ctx.rotate(rot);
    ctx.scale(1, c.ry / c.rx);
    const grad = ctx.createRadialGradient(0, 0, cr * 0.05, 0, 0, cr);
    grad.addColorStop(0, c.color);
    grad.addColorStop(0.6, c.color.replace(/[\d.]+\)$/, "0.24)"));
    grad.addColorStop(1, "rgba(0, 0, 0, 0)");
    ctx.fillStyle = grad;
    ctx.beginPath();
    ctx.arc(0, 0, cr, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }

  // 3. Soft internal Fresnel rim shading for true 3D spherical volume
  const fresnel = ctx.createRadialGradient(cx, cy, r * 0.62, cx, cy, r);
  fresnel.addColorStop(0, "rgba(255, 255, 255, 0)");
  fresnel.addColorStop(0.84, isDark ? "rgba(210, 238, 255, 0.14)" : "rgba(255, 255, 255, 0.26)");
  fresnel.addColorStop(1, isDark ? "rgba(12, 34, 72, 0.34)" : "rgba(1, 64, 140, 0.20)");
  ctx.fillStyle = fresnel;
  ctx.beginPath();
  ctx.arc(cx, cy, r, 0, Math.PI * 2);
  ctx.fill();

  // 4. Clean upper-left optical glass crescent highlight
  const spec = ctx.createRadialGradient(
    cx - r * 0.34,
    cy - r * 0.38,
    r * 0.02,
    cx - r * 0.26,
    cy - r * 0.32,
    r * 0.54,
  );
  spec.addColorStop(0, palette.specular);
  spec.addColorStop(0.55, palette.specular.replace(/[\d.]+\)$/, "0.18)"));
  spec.addColorStop(1, "rgba(255, 255, 255, 0)");
  ctx.fillStyle = spec;
  ctx.beginPath();
  ctx.arc(cx, cy, r, 0, Math.PI * 2);
  ctx.fill();

  ctx.restore();

  // Crisp 1px optical perimeter hairline
  ctx.beginPath();
  ctx.arc(cx, cy, r - 0.5, 0, Math.PI * 2);
  ctx.strokeStyle = palette.rimOuter;
  ctx.lineWidth = 1;
  ctx.stroke();
}

export function LiveVoiceOrbCanvas({
  visualState,
  muted,
  size,
  active = true,
}: LiveVoiceOrbCanvasProps) {
  const stateRef = useLatestRef({ visualState, muted, size, active });
  const controllerRef = useRef<{
    sync: (next: {
      readonly visualState: LiveVoiceOrbVisualState;
      readonly muted: boolean;
      readonly active: boolean;
      readonly size: number;
    }) => void;
  } | null>(null);

  // Stable React 19 ref callback (created once via lazy useState initializer) so parent
  // 1Hz timer or caption renders never tear down or restart the canvas rAF loop.
  const [attachCanvas] = useState(() => (canvas: HTMLCanvasElement | null) => {
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let appliedSize = 0;
    let appliedDpr = 0;
    const syncCanvasDimensions = (targetSize: number) => {
      const dpr = Math.min(2, typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1);
      if (targetSize === appliedSize && dpr === appliedDpr) return;
      appliedSize = targetSize;
      appliedDpr = dpr;
      canvas.width = Math.round(targetSize * dpr);
      canvas.height = Math.round(targetSize * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };

    const mediaQuery =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;
    const isReduced = () => mediaQuery?.matches === true;
    const isDark = () =>
      typeof document !== "undefined" && document.documentElement.classList.contains("dark");

    let rafId: number | null = null;
    let smoothedEnergy = 0.16;
    const startMs = performance.now();
    let lastSynced: {
      readonly visualState: LiveVoiceOrbVisualState;
      readonly muted: boolean;
      readonly active: boolean;
      readonly size: number;
    } | null = null;

    const renderOnce = (nowMs: number) => {
      const cur = stateRef.current;
      syncCanvasDimensions(cur.size);
      const levels = sampleLiveVoiceAudioLevels(cur.muted);
      const t = (nowMs - startMs) / 1000;
      const targetEnergy =
        cur.visualState === "muted" || cur.visualState === "error"
          ? 0
          : cur.visualState === "user_speaking"
            ? Math.max(0.35, levels.inputLevel)
            : cur.visualState === "assistant_speaking"
              ? Math.max(0.42 + 0.12 * Math.sin(t * 4.2), levels.outputLevel)
              : cur.visualState === "thinking"
                ? 0.34
                : cur.visualState === "connecting"
                  ? 0.24
                  : Math.max(0.12, levels.inputLevel * 0.7);
      smoothedEnergy += (targetEnergy - smoothedEnergy) * 0.18;
      drawOrbFrame(ctx, cur.size, t, cur.visualState, smoothedEnergy, isDark());
    };

    const stopLoop = () => {
      if (rafId !== null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
    };

    const tick = (nowMs: number) => {
      rafId = null;
      if (!stateRef.current.active || document.visibilityState !== "visible" || isReduced()) {
        return;
      }
      renderOnce(nowMs);
      rafId = requestAnimationFrame(tick);
    };

    const syncLoop = () => {
      stopLoop();
      renderOnce(performance.now());
      if (stateRef.current.active && document.visibilityState === "visible" && !isReduced()) {
        rafId = requestAnimationFrame(tick);
      }
    };

    controllerRef.current = {
      sync: (next) => {
        if (
          lastSynced !== null &&
          lastSynced.visualState === next.visualState &&
          lastSynced.muted === next.muted &&
          lastSynced.active === next.active &&
          lastSynced.size === next.size
        ) {
          return;
        }
        lastSynced = next;
        syncLoop();
      },
    };
    lastSynced = { ...stateRef.current };
    syncLoop();
    const onVisibility = () => syncLoop();
    document.addEventListener("visibilitychange", onVisibility);
    mediaQuery?.addEventListener?.("change", onVisibility);

    return () => {
      controllerRef.current = null;
      stopLoop();
      document.removeEventListener("visibilitychange", onVisibility);
      mediaQuery?.removeEventListener?.("change", onVisibility);
    };
  });

  // Post-commit state sync (no cleanup returned): passes live visual props as runtime data
  // so React Compiler memoizes strictly on [visualState, muted, active, size] — redrawing
  // reduced-motion frames and restarting rAF on Retry without resetting startMs/smoothedEnergy.
  const syncVisualProps = (node: HTMLSpanElement | null) => {
    if (!node) return;
    controllerRef.current?.sync({ visualState, muted, active, size });
  };

  return (
    <>
      <span ref={syncVisualProps} hidden aria-hidden="true" />
      <canvas
        ref={attachCanvas}
        width={size}
        height={size}
        style={{ width: size, height: size }}
        className="goat2-live-orb-canvas"
        data-live-orb-canvas=""
        data-orb-state={visualState}
        aria-hidden="true"
      />
    </>
  );
}
