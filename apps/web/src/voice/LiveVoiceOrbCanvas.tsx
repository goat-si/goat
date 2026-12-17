// Sculpted Velvet Acoustic Sphere for Live Voice (docs/MOTION.md §3, Phase 14B):
// Shares GOAT Bot's obsidian/porcelain radial velvet tokens with GPU-compositor transform & opacity layers only
// (zero per-frame canvas redraws, zero CSS filter blur, zero dashed SVG rings). Its pose follows damped springs
// (orbMotion.ts): user_speaking opens a soft outward concentric velvet ripple around a nearly still sphere,
// assistant_speaking modulates the sphere and inner harmonic 4-bar equalizer, interrupted contracts via ORB_SPRING_REST,
// transient states run a single clean masked conic-gradient inner-rim orbital light sweep.
// Preserves the exact 450ms silence-stop loop (SILENCE_LEVEL = 0.02, SILENCE_STOP_MS = 450, WAKE_CHECK_MS = 120,
// METER_FRESH_MS = 200) and full stillness under OS or GOAT reduced motion and hidden tabs.
import "../face/botFace3d.css";
import "./liveVoiceOrb.css";
import { useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { isDocumentReducedMotion } from "../motion/motionClock.ts";
import { sampleLiveVoiceAudioLevels } from "./liveVoiceAudioMeter.ts";
import { LiveIcon } from "./liveVoiceIcons.tsx";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";
import {
  ORB_SPRING_REST,
  ORB_SPRING_SPEECH,
  orbHarmonicBars,
  orbPoseTarget,
  springSettled,
  stepSpring,
  type OrbPose,
  type SpringState,
} from "./orbMotion.ts";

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

const RING_STATES: ReadonlySet<LiveVoiceOrbVisualState> = new Set([
  "connecting",
  "thinking",
  "working",
  "reconnecting",
  "switching",
]);
const AUDIBLE: ReadonlySet<LiveVoiceOrbVisualState> = new Set([
  "user_speaking",
  "assistant_speaking",
]);

interface OrbLayerRefs {
  sphere: HTMLSpanElement | null;
  ripple: HTMLSpanElement | null;
  barsWrap: HTMLSpanElement | null;
  bars: [HTMLSpanElement | null, HTMLSpanElement | null, HTMLSpanElement | null, HTMLSpanElement | null];
}

function applyOrbPose(
  layers: OrbLayerRefs,
  state: LiveVoiceOrbVisualState,
  pose: OrbPose,
  phase: number,
  reduced: boolean,
): void {
  const clampedScale = Math.max(0.5, Math.min(1.08, pose.scale));
  if (layers.sphere) {
    layers.sphere.style.transform = `scale(${clampedScale.toFixed(4)})`;
  }
  const clampedHalo = Math.max(0, Math.min(1, pose.halo));
  if (layers.ripple) {
    if (clampedHalo > 0.01) {
      // Reflect both vocal envelope (halo) and upper-band articulation (pose.inner from inputBands.high),
      // bounded <= 1.00 so the ripple stays inside the orb box even under overflow:hidden containers.
      const highEnergy = Math.max(0, Math.min(1, (pose.inner - 0.3) / 0.22));
      const rippleScale = 0.9 + 0.08 * clampedHalo + 0.02 * highEnergy;
      const rippleOpacity = 0.14 + 0.26 * clampedHalo + 0.1 * highEnergy;
      layers.ripple.style.transform = `scale(${rippleScale.toFixed(4)})`;
      layers.ripple.style.opacity = rippleOpacity.toFixed(3);
    } else {
      layers.ripple.style.transform = "scale(0.88)";
      layers.ripple.style.opacity = "0";
    }
  }
  const showBars = state === "assistant_speaking";
  if (layers.barsWrap) {
    layers.barsWrap.style.opacity = showBars ? "0.92" : "0";
  }
  if (showBars) {
    const heights = orbHarmonicBars(pose, phase, reduced);
    for (let i = 0; i < 4; i += 1) {
      const bar = layers.bars[i];
      if (bar) bar.style.transform = `scaleY(${heights[i]})`;
    }
  }
}

export function LiveVoiceOrbCanvas({ visualState, muted, size }: LiveVoiceOrbCanvasProps) {
  const stateRef = useLatestRef({ visualState, muted, size });
  const layersRef = useRef<OrbLayerRefs>({
    sphere: null,
    ripple: null,
    barsWrap: null,
    bars: [null, null, null, null],
  });
  const controllerRef = useRef<{ sync: () => void } | null>(null);

  // Stable mount-once ref callback: a parent re-render (1 Hz clock, transcript) never restarts the loop.
  const [attachOrb] = useState(() => (host: HTMLSpanElement | null) => {
    if (!host) return;
    const mediaQuery =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;

    let rafId: number | null = null;
    let wakeId: ReturnType<typeof setTimeout> | null = null;
    let freshId: ReturnType<typeof setTimeout> | null = null;
    let lastFrameMs: number | null = null;
    let quietSinceMs: number | null = null;
    let harmonicPhase = 0;
    let intersecting = true;

    const first = orbPoseTarget(
      stateRef.current.visualState,
      sampleLiveVoiceAudioLevels(stateRef.current.muted),
    );
    let scale: SpringState = { value: first.scale, velocity: 0 };
    let halo: SpringState = { value: first.halo, velocity: 0 };
    let innerForm: SpringState = { value: first.inner, velocity: 0 };

    // Pauses while offscreen, tab hidden, or reduced-motion (never on 20s data-motion-rest: calls are hands-free).
    const still = () =>
      !intersecting || document.visibilityState !== "visible" || isDocumentReducedMotion();
    const audible = () => AUDIBLE.has(stateRef.current.visualState);
    const targetNow = (nowMs?: number) => {
      const cur = stateRef.current;
      return orbPoseTarget(cur.visualState, sampleLiveVoiceAudioLevels(cur.muted, nowMs), still());
    };
    const paint = () => {
      applyOrbPose(
        layersRef.current,
        stateRef.current.visualState,
        { scale: scale.value, halo: halo.value, inner: innerForm.value },
        harmonicPhase,
        still(),
      );
    };
    const snapTo = (pose: OrbPose) => {
      scale = { value: pose.scale, velocity: 0 };
      halo = { value: pose.halo, velocity: 0 };
      innerForm = { value: pose.inner, velocity: 0 };
      paint();
    };
    const settledAt = (pose: OrbPose) =>
      springSettled(scale, pose.scale) &&
      springSettled(halo, pose.halo) &&
      springSettled(innerForm, pose.inner);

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
    const stopMeterFresh = () => {
      if (freshId !== null) clearTimeout(freshId);
      freshId = null;
    };
    const isVisible = () => intersecting && document.visibilityState === "visible";
    const startLoop = () => {
      stopWake();
      if (rafId === null) rafId = requestAnimationFrame(frame);
    };
    // Silence in an audible state: check the meter every 120ms instead of running rAF; sound restarts the loop.
    const scheduleWake = () => {
      if (wakeId !== null) return;
      wakeId = setTimeout(() => {
        wakeId = null;
        if (!audible() || still()) return;
        const levels = sampleLiveVoiceAudioLevels(stateRef.current.muted);
        const level =
          stateRef.current.visualState === "user_speaking" ? levels.inputLevel : levels.outputLevel;
        if (level >= SILENCE_LEVEL) startLoop();
        else scheduleWake();
      }, WAKE_CHECK_MS);
    };
    // Keeps the shared meter (and its "hearing you" latch) current ONLY while visible on screen and not running frames.
    const keepMeterFresh = () => {
      if (!isVisible()) {
        stopMeterFresh();
        return;
      }
      if (freshId !== null) return;
      freshId = setTimeout(() => {
        freshId = null;
        if (!isVisible()) return;
        if (rafId === null) {
          sampleLiveVoiceAudioLevels(stateRef.current.muted);
        }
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
      const clampedDt = Math.max(0, Math.min(64, Number.isFinite(dt) ? dt : 16));
      const target = targetNow(nowMs);
      const speaking = audible();
      const spring = speaking ? ORB_SPRING_SPEECH : ORB_SPRING_REST;
      scale = stepSpring(scale, target.scale, dt, spring);
      halo = stepSpring(halo, target.halo, dt, spring);
      innerForm = stepSpring(innerForm, target.inner, dt, spring);
      if (stateRef.current.visualState === "assistant_speaking") {
        harmonicPhase += (clampedDt / 1_000) * 6.5;
      }
      paint();
      const settled = settledAt(target);
      if (speaking) {
        const levels = sampleLiveVoiceAudioLevels(stateRef.current.muted, nowMs);
        const level =
          stateRef.current.visualState === "user_speaking" ? levels.inputLevel : levels.outputLevel;
        quietSinceMs = level >= SILENCE_LEVEL ? null : (quietSinceMs ?? nowMs);
        // Nothing to follow for 450 ms and the pose is at rest: stop rAF and wait for sound.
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
      const visible = isVisible();
      host.toggleAttribute("data-orb-paused", !visible);
      if (visible) keepMeterFresh();
      else stopMeterFresh();
      if (still()) {
        stopLoop();
        stopWake();
        snapTo(targetNow());
        return;
      }
      if (!audible()) stopWake();
      const target = targetNow();
      // A re-render that changes nothing for the orb (a transcript delta, the clock) never wakes rAF;
      // only a pose still to reach or an active audible level does.
      if (rafId === null && settledAt(target)) {
        paint();
        if (audible()) {
          const levels = sampleLiveVoiceAudioLevels(stateRef.current.muted);
          const level =
            stateRef.current.visualState === "user_speaking"
              ? levels.inputLevel
              : levels.outputLevel;
          if (level >= SILENCE_LEVEL) startLoop();
          else scheduleWake();
        }
        return;
      }
      startLoop();
    };

    const onTheme = () => {
      sync();
    };

    controllerRef.current = { sync };
    paint();
    sync();
    const intersectionObserver =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver((entries) => {
            const entry = entries.at(-1);
            if (!entry) return;
            const wasIntersecting = intersecting;
            intersecting = entry.isIntersecting;
            if (!wasIntersecting && intersecting) {
              // Refresh meter latch immediately on re-entry (docs/MOTION.md §3.3).
              sampleLiveVoiceAudioLevels(stateRef.current.muted);
            }
            sync();
          });
    intersectionObserver?.observe(host);
    const themeObserver =
      typeof MutationObserver === "undefined" ? null : new MutationObserver(onTheme);
    themeObserver?.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class", "style", "data-theme", "data-reduced-motion"],
    });
    document.addEventListener("visibilitychange", sync);
    mediaQuery?.addEventListener?.("change", sync);
    return () => {
      controllerRef.current = null;
      stopLoop();
      stopWake();
      stopMeterFresh();
      intersectionObserver?.disconnect();
      themeObserver?.disconnect();
      document.removeEventListener("visibilitychange", sync);
      mediaQuery?.removeEventListener?.("change", sync);
    };
  });

  // Post-commit sync (no cleanup returned): a new visual state, mute or size moves the pose or restarts the loop.
  const syncVisualProps = (node: HTMLSpanElement | null) => {
    if (node) controllerRef.current?.sync();
  };

  const glyph =
    visualState === "error" || visualState === "setup_needed"
      ? "alert"
      : muted || visualState === "muted"
        ? "micOff"
        : null;
  const ring = RING_STATES.has(visualState);
  const dim =
    visualState === "muted" || visualState === "ended" || visualState === "reconnecting";

  return (
    <span
      ref={attachOrb}
      className="goat2-live-orb"
      data-live-orb=""
      data-orb-state={visualState}
      data-orb-ring={ring ? visualState : undefined}
      data-orb-dim={dim ? "" : undefined}
      style={{ width: size, height: size }}
      aria-hidden="true"
    >
      <span
        key={visualState + ":" + String(muted) + ":" + String(size)}
        ref={syncVisualProps}
        hidden
      />
      <span
        ref={(el) => {
          layersRef.current.ripple = el;
        }}
        className="goat2-live-orb-ripple"
        data-orb-ripple=""
      />
      <span className="goat2-live-orb-core" data-orb-core="">
        <span
          ref={(el) => {
            layersRef.current.sphere = el;
          }}
          className="goat2-live-orb-sphere"
          data-orb-sphere=""
        >
          <span
            ref={(el) => {
              layersRef.current.barsWrap = el;
            }}
            className="goat2-live-orb-bars"
            data-orb-bars=""
          >
            {[0, 1, 2, 3].map((idx) => (
              <span
                key={idx}
                ref={(el) => {
                  layersRef.current.bars[idx] = el;
                }}
                className="goat2-live-orb-bar"
                data-orb-bar={idx}
              />
            ))}
          </span>
          {ring ? <span className="goat2-live-orb-ring" data-orb-ring-sweep="" /> : null}
        </span>
      </span>
      {glyph && size >= 24 ? (
        <span className="goat2-live-orb-glyph" data-orb-glyph={glyph}>
          <LiveIcon name={glyph} size={Math.max(12, Math.round(size * 0.42))} />
        </span>
      ) : null}
    </span>
  );
}
