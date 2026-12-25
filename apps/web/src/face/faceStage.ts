// The page's stage for bot faces: which face moves now, and when it stops. It lives outside React, so a move, a scroll or
// a change of owner renders nothing. Every mounted face that may ever move has a seat here. The canvas and touch
// (liveFace.ts) and the worker with the engine load on demand, after the first paint, when a face first has to move.
// Until it is there, and whenever it fails, the still SVG stays on screen.
import type { GoatBotFaceState } from "@goat2/client/bot-face-head";
import { createFaceMotionArbiter, FACE_MOTION_RANK, faceMotionEligible, faceMotionStatePriority } from "@goat2/client/bot-face-motion";
import type { FaceMove, FaceRigId } from "@goat2/bot-face/engine/still";
import { getReducedMotion, subscribeReducedMotion } from "../hooks/useAppearancePrefs.ts";
import { readMotionRest, subscribeMotionRest } from "../motion/motionRest.ts";
import type { LiveFace } from "./liveFace.ts";
import { behindDialog, watchDialogs } from "./openDialog.ts";
import { HERO_MIN_PX } from "./StillFace.tsx";

/** What a seat needs to know about its face. */
export interface FaceSubject {
  readonly rig: FaceRigId;
  /** The shape's or the person's colour. null is GOAT in obsidian or porcelain. */
  readonly color: string | null;
  /** The bot. Another one gets a canvas of its own. */
  readonly seed: string;
  readonly size: number;
  readonly state: GoatBotFaceState;
  /** FACE_MOTION_RANK of the place. */
  readonly rank: number;
  readonly since: number | null;
}

/** Something the person or the page asks of a face. It is kept for a moment while the engine loads. */
export type FaceRequest = (live: LiveFace) => void;

const TOUCH_HOLD_MS = 3000;
/** The head shake with the time it takes to settle. */
const SHAKE_MS = 2500;
const REQUEST_KEPT_MS = 1500;
const RETRY_MS = 30_000;

type LiveModule = typeof import("./liveFace.ts");
let live: LiveModule | null = null;
let loading = false;
/** When the engine last failed to load or run for the whole page. Every face stays still for a while after that. */
let failedAt = -Infinity;
let retryTimer = 0;

/** Fetches the engine once the page has painted. A failed fetch is tried again when a face next asks, not at once. */
function load(): void {
  if (loading) return;
  loading = true;
  requestAnimationFrame(() => setTimeout(() => {
    import("./liveFace.ts").then(
      (module) => {
        live = module;
        for (const seat of seats) seat.sync();
      },
      () => {
        loading = false;
        failPage();
      },
    );
  }));
}

const arbiter = createFaceMotionArbiter();
const seats = new Set<FaceSeat>();
let lastLabel = 0;
const OS_REDUCED = "(prefers-reduced-motion: reduce)";
const osReduced = () => typeof matchMedia === "function" && matchMedia(OS_REDUCED).matches;
const still = () => getReducedMotion() || osReduced();
const pageVisible = () => document.visibilityState === "visible";
/** Faces with nothing to report move as ambient motion, so they stop while the page rests. */
const AMBIENT_FACES: ReadonlySet<GoatBotFaceState> = new Set(["idle", "sleeping"]);
const syncAll = () => {
  for (const seat of seats) seat.sync();
};

/** The worker is shared, so one failure counts for every face and the next one does not try in its place. */
function failPage(): void {
  failedAt = performance.now();
  syncAll();
  // All faces come back together, so the right one moves first.
  clearTimeout(retryTimer);
  retryTimer = window.setTimeout(syncAll, RETRY_MS + 100);
}

let settling = false;
/**
 * Starts and stops faces once every claim of this turn is in. A list that comes on screen claims a hundred times, and only
 * the face that wins gets an engine. The face that loses the slot stops before the next one starts.
 */
function settle(): void {
  if (settling) return;
  settling = true;
  queueMicrotask(() => {
    settling = false;
    for (const seat of seats) seat.stopIfOut();
    for (const seat of seats) seat.startIfIn();
  });
}

let observer: IntersectionObserver | null = null;
const seatOf = new WeakMap<Element, FaceSeat>();
/** One observer and one set of page listeners for every face, from the first seat on. */
function watch(): IntersectionObserver | null {
  if (observer !== null || typeof IntersectionObserver === "undefined") return observer;
  observer = new IntersectionObserver((entries) => {
    for (const entry of entries) seatOf.get(entry.target)?.see(entry.isIntersecting);
  });
  document.addEventListener("visibilitychange", syncAll);
  if (typeof matchMedia === "function") matchMedia(OS_REDUCED).addEventListener?.("change", syncAll);
  subscribeReducedMotion(syncAll);
  subscribeMotionRest(syncAll);
  watchDialogs(syncAll);
  arbiter.subscribe(settle);
  return observer;
}

export class FaceSeat {
  readonly label = ++lastLabel;
  element: HTMLElement | null = null;
  subject: FaceSubject | null = null;
  onScreen = false;
  private face: LiveFace | null = null;
  private unwire: (() => void) | null = null;
  /** When the drawing failed on this face alone. It stays a still picture for a while after that. */
  private brokenAt = -Infinity;
  /** A failed run still owes its one head shake. */
  private owesShake = false;
  private shakeTimer = 0;
  private touchTimer = 0;
  private touchedUntil = 0;
  private requests: { readonly run: FaceRequest; readonly until: number }[] = [];

  /** The ref of the face's box. */
  readonly attach = (element: HTMLElement | null): (() => void) | undefined => {
    if (element === null) return;
    this.element = element;
    seats.add(this);
    seatOf.set(element, this);
    if (this.subject !== null) watch()?.observe(element);
    return () => {
      observer?.unobserve(element);
      seats.delete(this);
      this.onScreen = false;
      this.sync();
      this.element = null;
    };
  };

  /** null for a face that never moves: a picture, or up to 20 px. */
  update(subject: FaceSubject | null): void {
    const before = this.subject;
    this.subject = subject;
    if (subject?.state !== before?.state) {
      // A failure that was already there when a list appears is old news. A chat that opens shows it once.
      this.owesShake = subject?.state === "failed" && (before !== null || subject.rank >= FACE_MOTION_RANK.header);
      clearTimeout(this.shakeTimer);
      this.shakeTimer = 0;
    }
    if (this.element !== null && (subject === null) !== (before === null)) {
      if (subject === null) {
        observer?.unobserve(this.element);
        this.onScreen = false;
      } else watch()?.observe(this.element);
    }
    if (subject !== null && before !== null && this.face !== null) {
      if (subject.rig !== before.rig || subject.seed !== before.seed) this.stop(false);
      else this.face.update(subject);
    }
    if (subject?.rig !== before?.rig) this.brokenAt = -Infinity;
    this.sync();
  }

  see(onScreen: boolean): void {
    if (this.onScreen === onScreen) return;
    this.onScreen = onScreen;
    this.sync();
  }

  /** On screen, and the person has not asked for less motion. */
  private get seen(): boolean {
    return performance.now() - Math.max(this.brokenAt, failedAt) > RETRY_MS && this.subject !== null && this.element !== null && this.onScreen && !still();
  }

  /** The page is in use as far as this face is concerned (motionRest.ts). */
  get awake(): boolean {
    const rest = readMotionRest();
    return pageVisible() && rest !== "away" && !(rest === "resting" && this.subject !== null && AMBIENT_FACES.has(this.subject.state));
  }

  /** The canvas draws this face now. */
  get moving(): boolean {
    return this.face !== null;
  }

  /** A dialog lies over this face, so it rests, also when the dialog shows none. */
  private get covered(): boolean {
    return this.element !== null && behindDialog(this.element);
  }

  /** Claims the slot or gives it back. Safe to call at any time. */
  sync(): void {
    const { subject } = this;
    if (subject === null || !this.seen) {
      this.stop(false);
      this.requests.length = 0;
      this.unwire?.();
      this.unwire = null;
      this.endTouch();
      arbiter.release(this.label);
      return;
    }
    const { covered } = this;
    // The page's rest can last for hours, so the face goes back to its still picture. A hidden tab only pauses it. Under a
    // dialog a touch ends also when the engine still loads, or it would hold the slot against the dialog's own face.
    if (covered || (this.face !== null && pageVisible() && !this.awake)) {
      this.endTouch();
      this.stop(true);
    }
    if (covered) this.requests.length = 0;
    const hero = subject.size >= HERO_MIN_PX;
    if (!hero) {
      if (this.unwire !== null) {
        this.unwire();
        this.unwire = null;
        this.endTouch();
      }
    } else if (live !== null && this.unwire === null && this.element !== null) this.unwire = live.wireTouch(this, this.element);
    // A face that has nothing left to play keeps the slot until another face wants it, so its pose does not jump.
    const quiet = subject.state === "connecting" || (subject.state === "failed" && !this.owesShake);
    const eligible = faceMotionEligible({ state: subject.state, visible: true, active: true, reducedMotion: false }) && !quiet && !covered;
    if (eligible || this.face !== null) {
      arbiter.claim(this.label, faceMotionStatePriority(subject.state, this.owesShake) * 10 + subject.rank, subject.since);
    } else arbiter.release(this.label);
    settle();
  }

  private get in(): boolean {
    return this.seen && arbiter.owner() === this.label;
  }

  stopIfOut(): void {
    if (!this.in) this.stop(true);
  }

  startIfIn(): void {
    if (!this.in || this.subject === null) return;
    if (this.face === null) {
      if (this.awake) this.start(this.subject);
      return;
    }
    const visible = pageVisible();
    this.face.pause(!visible);
    if (visible) {
      this.beginShake();
      return;
    }
    this.endTouch();
    this.endShake();
  }

  private start(subject: FaceSubject): void {
    if (live === null) {
      load();
      return;
    }
    if (this.element === null) return;
    this.face = live.createLiveFace(this.element, subject, (wholePage) => {
      if (wholePage) {
        failPage();
        return;
      }
      this.brokenAt = performance.now();
      this.sync();
    });
    if (this.face === null) {
      failPage();
      return;
    }
    const now = performance.now();
    for (const { run, until } of this.requests.splice(0)) if (until > now) run(this.face);
    this.beginShake();
  }

  /** The engine shakes the head as soon as it has the failed state, also when the face was already moving. */
  private beginShake(): void {
    if (!this.owesShake || this.shakeTimer !== 0) return;
    this.shakeTimer = window.setTimeout(() => {
      this.endShake();
      this.sync();
    }, SHAKE_MS);
  }

  private stop(fade: boolean): void {
    const { face } = this;
    if (face === null) return;
    this.face = null;
    face.stop(fade);
    this.endShake();
  }

  /** Once the shake has begun it counts as played. */
  private endShake(): void {
    if (this.shakeTimer === 0) return;
    clearTimeout(this.shakeTimer);
    this.shakeTimer = 0;
    this.owesShake = false;
  }

  /** Also lets go of a held head, which may hear of no release: it shrank, or the page rests. */
  private endTouch(): void {
    if (this.face?.held === true) {
      this.face.held = false;
      this.face.input("dragEnd");
    }
    clearTimeout(this.touchTimer);
    this.touchTimer = 0;
    arbiter.releaseTouch(this.label);
  }

  /** Runs now, or as soon as the engine is there if that is soon. */
  request(run: FaceRequest): void {
    if (!this.seen) return;
    if (this.face !== null) {
      run(this.face);
      return;
    }
    const now = performance.now();
    this.requests = [...this.requests.filter(({ until }) => until > now), { run, until: now + REQUEST_KEPT_MS }];
  }

  /** The person deals with this face: it has the slot until 3 s after the last input. */
  touch(run: FaceRequest): void {
    const { subject } = this;
    // A pointer that moves does not wake a page that rests, so it does not wake its faces. A press or a key does.
    if (subject === null || !this.seen || !this.awake || this.covered) return;
    this.touchedUntil = performance.now() + TOUCH_HOLD_MS;
    arbiter.touch(this.label);
    this.sync();
    this.request(run);
    if (this.touchTimer === 0) this.waitForTouchEnd(TOUCH_HOLD_MS);
  }

  private waitForTouchEnd(ms: number): void {
    this.touchTimer = window.setTimeout(() => {
      const left = this.face?.held === true ? TOUCH_HOLD_MS : this.touchedUntil - performance.now();
      if (left > 1) {
        this.waitForTouchEnd(left);
        return;
      }
      this.endTouch();
    }, ms);
  }
}

/** The hero face a page shows, for input that happens elsewhere on it. */
function heroSeat(root: Node): FaceSeat | null {
  let best: FaceSeat | null = null;
  for (const seat of seats) {
    if (seat.onScreen && seat.subject !== null && seat.subject.size >= HERO_MIN_PX && root.contains(seat.element) && seat.subject.rank >= (best?.subject?.rank ?? 0)) best = seat;
  }
  return best;
}

/** Where the person looks or writes. */
export type FaceTarget = Element | { readonly x: number; readonly y: number };

/** Turns the hero face inside root toward something for a while. */
export function lookFace(root: Node | null, target: FaceTarget, holdMs = 1400): void {
  if (root !== null) heroSeat(root)?.touch((face) => face.lookToward(target, holdMs));
}

/** Plays a move on the hero face inside root. */
export function playFace(root: Node | null, move: FaceMove): void {
  if (root !== null) heroSeat(root)?.touch((face) => face.play(move));
}

/** The person writes to the bot or sends: a hero face on the page looks down at the text, or nods. */
export function signalFace(signal: "typing" | "send"): void {
  if (seats.size === 0) return;
  if (signal === "send") playFace(document.body, "nod");
  else if (document.activeElement !== null && document.activeElement !== document.body) lookFace(document.body, document.activeElement);
}
