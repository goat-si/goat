// The page's side of a moving face: its canvas over the still SVG, the theme's colours, and what the person does to it.
// The engine and the drawing are in a worker (face.worker.ts). faceStage.ts loads this file when a face first has to move.
import type { FaceMove } from "@goat2/bot-face/engine/still";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import { CLEAR, isNearBlack } from "./edgeLight.tsx";
import type { FaceSubject, FaceTarget } from "./faceStage.ts";
import { type FaceInks, type FaceInput, type FacePicture, faceSheet, type FromFaceWorker, type ToFaceWorker } from "./faceWire.ts";
import { nextStartSeed } from "./startSeeds.ts";

export { wireTouch } from "./faceTouch.ts";

/** How long a face that gives up the slot takes to go back to its still picture. */
const HAND_BACK_MS = 150;
/** The worker outlives its last face this long, so a face that comes back soon does not load the engine again. */
export const IDLE_WORKER_MS = 30_000;
/** A reclaim pass ends an idle worker sooner, but never under a face that still fades out. */
export const RECLAIM_WORKER_MIN_IDLE_MS = 1000;

const faces = new Map<number, LiveFace>();
let lastId = 0;
let worker: Worker | null = null;
let idleSince = 0;
let idleTimer: ReturnType<typeof setTimeout> | undefined;

/** Starts the clock of a worker that draws no face. The next face stops it. */
function restWorker(): void {
  if (worker === null || faces.size > 0) return;
  clearTimeout(idleTimer);
  idleSince = Date.now();
  idleTimer = setTimeout(endIdleWorker, IDLE_WORKER_MS);
}

function endIdleWorker(): void {
  if (worker === null || faces.size > 0) return;
  clearTimeout(idleTimer);
  worker.terminate();
  worker = null;
}

registerIdleReclaimer(({ now, reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  if (now - idleSince >= RECLAIM_WORKER_MIN_IDLE_MS) endIdleWorker();
});

/** The page's one face worker. When it cannot load or run, every face it draws goes back to its still picture. */
function faceWorker(): Worker {
  if (worker !== null) return worker;
  const made = new Worker(new URL("./face.worker.ts", import.meta.url), { type: "module" });
  made.onmessage = ({ data }: MessageEvent<FromFaceWorker>) => {
    const face = faces.get(data.id);
    if (data.type === "shown") face?.show();
    else if (data.type === "lost") face?.hide();
    else face?.fail(false);
  };
  made.onerror = (event) => {
    event.preventDefault();
    made.terminate();
    if (worker === made) worker = null;
    for (const face of [...faces.values()]) face.fail(true);
  };
  worker = made;
  // Until its face is in: a face that cannot start leaves no worker behind.
  restWorker();
  return made;
}

export class LiveFace {
  /** The person holds the head. */
  held = false;
  /** Told true when the shared worker is gone, and false when only this face cannot be drawn. */
  readonly fail: (wholePage: boolean) => void;
  private readonly id = ++lastId;
  private readonly seed = nextStartSeed();
  /** Its own worker: a face never wakes a new one to say that it stops. */
  private readonly worker = faceWorker();
  private readonly host: HTMLElement;
  private readonly canvas = document.createElement("canvas");
  private readonly theme: MutationObserver;
  private zoom: MediaQueryList | null = null;
  private subject: FaceSubject;
  private paused = false;

  constructor(host: HTMLElement, subject: FaceSubject, fail: (wholePage: boolean) => void) {
    this.host = host;
    this.subject = subject;
    this.fail = fail;
    const { canvas } = this;
    canvas.setAttribute("aria-hidden", "true");
    canvas.dataset.faceCanvas = "";
    const look = this.look();
    canvas.width = look.sheet.width;
    canvas.height = look.sheet.height;
    const offscreen = canvas.transferControlToOffscreen();
    // Behind the needs-you dot, which stays where it is.
    host.insertBefore(canvas, host.firstElementChild?.nextSibling ?? null);
    faces.set(this.id, this);
    clearTimeout(idleTimer);
    this.tell({ type: "start", canvas: offscreen, ...look }, [offscreen]);
    this.theme = new MutationObserver(this.refresh);
    this.theme.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "style", "data-theme"] });
    this.watchZoom();
  }

  /** The canvas has a picture and takes over from the still one. */
  show(): void {
    this.host.dataset.faceLive = "";
  }

  /** The canvas is empty: the still picture comes back until it has one again. */
  hide(): void {
    delete this.host.dataset.faceLive;
  }

  update(subject: FaceSubject): void {
    const before = this.subject;
    this.subject = subject;
    if (subject.state !== before.state || subject.size !== before.size || subject.color !== before.color) this.refresh();
  }

  input(...input: FaceInput): void {
    this.tell({ type: "input", input });
  }

  play(move: FaceMove): void {
    this.input("play", move);
  }

  lookToward(target: FaceTarget, holdMs: number): void {
    const box = this.host.getBoundingClientRect();
    const at = target instanceof Element ? writingPoint(target) : target;
    const x = at.x - (box.left + box.width / 2);
    const y = at.y - (box.top + box.height / 2);
    const far = Math.max(Math.abs(x), Math.abs(y), box.width);
    this.input("lookAt", x / far, -y / far, holdMs);
  }

  pause(paused: boolean): void {
    if (this.paused === paused) return;
    this.paused = paused;
    this.tell({ type: "pause", paused });
  }

  stop(fade: boolean): void {
    faces.delete(this.id);
    this.tell({ type: "stop" });
    restWorker();
    this.theme.disconnect();
    this.zoom?.removeEventListener("change", this.onZoom);
    const { canvas, host } = this;
    const shown = host.dataset.faceLive !== undefined;
    this.hide();
    if (!fade || !shown || typeof canvas.animate !== "function") canvas.remove();
    else canvas.animate({ opacity: [1, 0] }, { duration: HAND_BACK_MS, fill: "forwards" }).onfinish = () => canvas.remove();
  }

  private tell(message: ToFaceWorker extends infer M ? (M extends unknown ? Omit<M, "id"> : never) : never, transfer: Transferable[] = []): void {
    this.worker.postMessage({ id: this.id, ...message } as ToFaceWorker, transfer);
  }

  private look(): { readonly picture: FacePicture; readonly inks: FaceInks; readonly sheet: ReturnType<typeof faceSheet> } {
    const { rig, color, size, state } = this.subject;
    const sheet = faceSheet(size, window.devicePixelRatio || 1);
    this.canvas.style.cssText = sheet.style;
    const style = getComputedStyle(this.host);
    const token = (name: string, otherwise: string) => style.getPropertyValue(name).trim() || otherwise;
    return {
      picture: { rig, color, seed: this.seed, size, state },
      inks: {
        high: token("--g3d-velvet-hi", "#2B2D32"),
        middle: token("--g3d-velvet-mid", "#121316"),
        core: token("--g3d-velvet-core", "#08090B"),
        sheen: token("--g3d-sheen", "rgb(255 255 255 / 0.06)"),
        ground: token("--g3d-ground", "rgb(0 0 0 / 0.14)"),
        eyes: token("--g3d-eye", "#FFFFFF"),
        near: token("--g3d-near", "#30333A"),
        memberEyes: token("--goat2-bot-face-eyes", "#FFFFFF"),
        edge: color !== null && isNearBlack(color) ? token("--g3d-edge", CLEAR) : null,
      },
      sheet,
    };
  }

  private readonly refresh = (): void => this.tell({ type: "update", ...this.look() });

  /** A query for the current pixel ratio changes once, when the ratio does. */
  private watchZoom(): void {
    if (typeof matchMedia !== "function") return;
    this.zoom = matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    this.zoom.addEventListener?.("change", this.onZoom, { once: true });
  }

  private readonly onZoom = (): void => {
    this.watchZoom();
    this.refresh();
  };
}

/** null when this browser cannot draw off the main thread. */
export function createLiveFace(host: HTMLElement, subject: FaceSubject, fail: (wholePage: boolean) => void): LiveFace | null {
  try {
    return new LiveFace(host, subject, fail);
  } catch {
    return null;
  }
}

let measuring: CanvasRenderingContext2D | null | undefined;
/** One canvas measures every text: this runs on each key the person types. */
function measuringContext(): CanvasRenderingContext2D | null {
  if (measuring === undefined) {
    const canvas = document.createElement("canvas");
    canvas.width = 1;
    canvas.height = 1;
    measuring = canvas.getContext("2d");
  }
  return measuring;
}

/** The caret of a field that has one, else the middle of the element. */
function writingPoint(element: Element): { readonly x: number; readonly y: number } {
  const box = element.getBoundingClientRect();
  const y = box.top + box.height / 2;
  if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement) {
    const context = measuringContext();
    if (context !== null) {
      const style = getComputedStyle(element);
      context.font = style.font;
      const text = element.value.slice(0, element.selectionEnd ?? element.value.length);
      return { x: box.left + Math.min(box.width, parseFloat(style.paddingLeft) + context.measureText(text).width), y };
    }
  }
  const selection = document.getSelection();
  if (selection !== null && selection.rangeCount > 0 && element.contains(selection.focusNode)) {
    const caret = selection.getRangeAt(0).getBoundingClientRect();
    if (caret.height > 0) return { x: caret.left, y: caret.top + caret.height / 2 };
  }
  return { x: box.left + box.width / 2, y };
}
