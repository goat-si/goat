// GOAT 2 seam (lane F, face engine): v1's face hooks (apps/web/src/components/goatBot/useGoatBotFace.ts @916b5ccc1b2),
// copied: the face state with its hold (useGoatBotFaceState, :31-46) and the page's one moving face
// (useGoatBotFaceMotion, :110-170: a face moves only while reading or working, on screen, in a visible tab, without
// reduced motion, and only if it holds the page's one motion, header first, then list, then rail). v1's file also reads
// a conversation's turn items for its session faces, which GOAT 2 passes in as the face input instead.
import { deadlineStore } from "~/runtime-overrides/client-runtime/clock.ts";
import { advanceGoatBotFace, goatBotFaceKey, type GoatBotFaceInput } from "~/runtime-overrides/client-runtime/goatBot/index.ts";
import {
  createFaceMotionArbiter,
  faceMotionEligible,
  faceMotionStatePriority,
  goatBotFaceMotion,
  type FaceMotion,
} from "@goat2/client/bot-face-motion";
import { type GoatBotFaceState } from "@goat2/client/bot-face-head";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useStableCallback } from "../hooks/useStableCallback";
import { useReducedMotion } from "../hooks/useAppearancePrefs.ts";

export function useDeadlinePassed(deadlineMs: number | null): boolean {
  const store = deadlineStore(deadlineMs);
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}

/**
 * The face to show. It re-reads the clock only when the inputs change or a hold, the finished
 * beat or the sleep threshold passes, so an idle face never re-renders on its own.
 */
export function useGoatBotFaceState(input: GoatBotFaceInput): GoatBotFaceState {
  const key = goatBotFaceKey(input);
  // The clock is read inside the updaters so a restarted render gets the current time.
  const [track, setTrack] = useState(() => advanceGoatBotFace(null, input, Date.now()));
  const due = useDeadlinePassed(track.wakeAt);
  if (track.key !== key || due) {
    setTrack((previous) => advanceGoatBotFace(previous, input, Date.now()));
  }
  return track.hold.shown;
}

// One page is one screen: at most one face on it moves.
const faceMotionArbiter = createFaceMotionArbiter();
let lastFaceLabel = 0;
const nextFaceLabel = () => ++lastFaceLabel;

function subscribePageVisibility(onChange: () => void) {
  document.addEventListener("visibilitychange", onChange);
  return () => document.removeEventListener("visibilitychange", onChange);
}
const readPageVisible = () => document.visibilityState === "visible";

const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";
function subscribeReducedMotion(onChange: () => void) {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => {};
  }
  const query = window.matchMedia(REDUCED_MOTION_QUERY);
  query.addEventListener("change", onChange);
  return () => query.removeEventListener("change", onChange);
}
const readReducedMotion = () =>
  typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia(REDUCED_MOTION_QUERY).matches
    : false;

export function useGoatBotFaceMotion(
  state: GoatBotFaceState | undefined,
  place: { readonly rank: number; readonly since: number | null } | undefined,
  options?: { readonly seed?: string | null | undefined; readonly alwaysAnimate?: boolean | undefined },
): {
  readonly watch: (element: HTMLElement | null) => (() => void) | undefined;
  readonly motion: FaceMotion | null;
} {
  const [label] = useState(nextFaceLabel);
  const [onScreen, setOnScreen] = useState(false);
  // One identity for the life of the face, so re-renders never re-attach the observer.
  const watch = useStableCallback((element: HTMLElement | null) => {
    if (element === null || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver((entries) => {
      const entry = entries.at(-1);
      if (entry) setOnScreen(entry.isIntersecting);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      setOnScreen(false);
    };
  });
  const pageVisible = useSyncExternalStore(subscribePageVisibility, readPageVisible);
  // v1 reads only the OS setting (useGoatBotFace.ts:120-126,156); GOAT 2's Settings > Appearance "Reduce motion"
  // stills faces too (PRD part6 appearance: motion "reduce" applies to bot face motion).
  const osReducedMotion = useSyncExternalStore(subscribeReducedMotion, readReducedMotion);
  const settingReducedMotion = useReducedMotion();
  const reducedMotion = osReducedMotion || settingReducedMotion;
  const alwaysAnimate = options?.alwaysAnimate === true;
  const eligible =
    state !== undefined &&
    place !== undefined &&
    faceMotionEligible({ state, visible: onScreen, active: pageVisible, reducedMotion });
  const priority = state !== undefined ? faceMotionStatePriority(state) : 0;
  const rank = priority * 10 + (place?.rank ?? 0);
  const since = place?.since ?? null;
  useEffect(() => {
    if (!eligible || alwaysAnimate) return;
    faceMotionArbiter.claim(label, rank, since);
    return () => faceMotionArbiter.release(label);
  }, [eligible, alwaysAnimate, label, rank, since]);
  const owner = useSyncExternalStore(faceMotionArbiter.subscribe, faceMotionArbiter.owner);
  const active = eligible && (alwaysAnimate || owner === label) && state !== undefined;
  return {
    watch,
    motion: active ? goatBotFaceMotion(state, options?.seed) : null,
  };
}
