// The engine, its canvas and its clock for one face. It asks for frames one by one: none while the engine rests, when a
// timer wakes it, and none at all while it is paused or stopped. Active ticks are capped at <=30fps via timers so a
// 120Hz ProMotion display never spins CVDisplayLink/rAF back-to-back. face.worker.ts runs it off the page's main thread.
import { createFaceEngine, FACE_RIG, type FaceEngine, faceSizeRule } from "@goat2/bot-face/engine";
import { FacePainter } from "./facePainter.ts";
import type { FaceInks, FaceInput, FacePicture, FaceSheet } from "./faceWire.ts";

/** Hard ceiling for active face ticks (Audit #4 P0-6: avoids 60/120Hz ProMotion CVDisplayLink spin). */
const MAX_FACE_FPS = 30;

export class FaceMotor {
  private readonly engine: FaceEngine;
  private readonly painter: FacePainter;
  private readonly fail: () => void;
  private readonly shown: () => void;
  private picture: FacePicture;
  private last = 0;
  private frame = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private paused = false;
  private stopped = false;
  /** The clock stands until the first picture is on screen, so the face starts to move from its still picture. */
  private begun = false;

  constructor(canvas: OffscreenCanvas, picture: FacePicture, inks: FaceInks, sheet: FaceSheet, shown: () => void, lost: () => void, fail: () => void) {
    this.picture = picture;
    this.shown = shown;
    this.fail = fail;
    this.engine = createFaceEngine({ rig: picture.rig, seed: picture.seed, sizePx: picture.size, state: picture.state });
    this.painter = new FacePainter(FACE_RIG, canvas, picture, inks, sheet);
    this.painter.draw(this.engine.frame());
    // The browser may empty the canvas at any time, for example when its GPU process restarts. A resting face draws nothing
    // by itself, so it has to be told.
    canvas.oncontextlost = lost;
    canvas.oncontextrestored = () => {
      this.painter.forget();
      this.painter.draw(this.engine.frame());
      shown();
    };
    this.begin();
  }

  private targetFps(): number {
    const ruleFps = faceSizeRule(this.picture.size).fps;
    return ruleFps > 0 ? Math.min(MAX_FACE_FPS, ruleFps) : 0;
  }

  /** The second frame after construction, the first picture has reached the screen. */
  private begin(): void {
    if (this.begun || this.paused || this.stopped || this.frame !== 0) return;
    this.frame = requestAnimationFrame(() => {
      if (this.paused || this.stopped) {
        this.frame = 0;
        return;
      }
      this.frame = requestAnimationFrame(() => {
        this.frame = 0;
        if (this.paused || this.stopped) return;
        this.begun = true;
        this.last = performance.now();
        this.shown();
        this.ask();
      });
    });
  }

  update(picture: FacePicture, inks: FaceInks, sheet: FaceSheet): void {
    if (this.stopped) return;
    const before = this.picture;
    this.picture = picture;
    this.catchUp(performance.now());
    if (picture.size !== before.size) this.engine.setSize(picture.size);
    if (picture.state !== before.state) this.engine.setState(picture.state);
    this.painter.refresh(picture, inks, sheet);
    this.painter.draw(this.engine.frame());
    if (this.targetFps() <= 0) {
      this.halt();
      return;
    }
    this.ask();
  }

  /** The engine's clock is brought to now first, so a rest that an input ends counts in full. */
  input([name, ...values]: FaceInput): void {
    if (this.stopped) return;
    this.catchUp(performance.now());
    (this.engine[name] as (...values: readonly unknown[]) => void)(...values);
    this.ask();
  }

  pause(paused: boolean): void {
    if (this.stopped || this.paused === paused) return;
    this.paused = paused;
    if (paused) this.halt();
    else if (this.begun) this.ask();
    else this.begin();
  }

  stop(): void {
    this.stopped = true;
    this.paused = true;
    this.halt();
  }

  private halt(): void {
    if (this.frame !== 0) cancelAnimationFrame(this.frame);
    clearTimeout(this.timer);
    this.frame = 0;
    this.timer = undefined;
  }

  private ask(): void {
    if (!this.begun || this.paused || this.stopped || this.frame !== 0 || this.targetFps() <= 0) return;
    clearTimeout(this.timer);
    this.timer = undefined;
    this.frame = requestAnimationFrame(this.tick);
  }

  private wait(ms: number): void {
    if (!this.begun || this.paused || this.stopped || this.targetFps() <= 0) return;
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.ask();
    }, Math.max(1, ms));
  }

  private catchUp(now: number): void {
    if (!this.begun || now <= this.last) return;
    this.engine.advance(now - this.last);
    this.last = now;
  }

  private readonly tick = (_frameTime: number): void => {
    this.frame = 0;
    if (this.paused || this.stopped) return;
    const fps = this.targetFps();
    if (fps <= 0) return;
    const gap = 1000 / fps;
    // After a timer the browser may hand out the frame it has just missed, whose time is in the past.
    const now = performance.now();
    // A 120Hz ProMotion screen faster than the face's own rate waits via a timer instead of spinning rAF.
    if (now - this.last < gap - 6 && this.engine.nextWakeMs() === 0 && now > this.last) {
      this.wait(Math.ceil(gap - (now - this.last)));
      return;
    }
    try {
      this.catchUp(now);
      this.painter.draw(this.engine.frame());
    } catch {
      this.stop();
      this.fail();
      return;
    }
    const rest = this.engine.nextWakeMs();
    // Always space ticks by at least the 30fps frame interval via a timer so CVDisplayLink never spins.
    const wait = rest > 0 ? Math.max(rest, gap - 4) : Math.max(1, Math.round(gap - 4));
    this.wait(wait);
  };
}
