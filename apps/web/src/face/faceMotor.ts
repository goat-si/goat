// The engine, its canvas and its clock for one face. It asks for frames one by one: none while the engine rests, when a
// timer wakes it, and none at all while it is paused or stopped. face.worker.ts runs it off the page's main thread.
import { createFaceEngine, FACE_RIG, type FaceEngine, faceSizeRule } from "@goat2/bot-face/engine";
import { FacePainter } from "./facePainter.ts";
import type { FaceInks, FaceInput, FacePicture, FaceSheet } from "./faceWire.ts";

export class FaceMotor {
  private readonly engine: FaceEngine;
  private readonly painter: FacePainter;
  private readonly fail: () => void;
  private picture: FacePicture;
  private last = 0;
  private frame = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private paused = false;
  /** The clock stands until the first picture is on screen, so the face starts to move from its still picture. */
  private begun = false;

  constructor(canvas: OffscreenCanvas, picture: FacePicture, inks: FaceInks, sheet: FaceSheet, shown: () => void, lost: () => void, fail: () => void) {
    this.picture = picture;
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
    // The second frame after it, the first picture has reached the screen.
    this.frame = requestAnimationFrame(() => {
      this.frame = requestAnimationFrame(() => {
        this.frame = 0;
        this.begun = true;
        this.last = performance.now();
        shown();
        this.ask();
      });
    });
  }

  update(picture: FacePicture, inks: FaceInks, sheet: FaceSheet): void {
    const before = this.picture;
    this.picture = picture;
    this.catchUp(performance.now());
    if (picture.size !== before.size) this.engine.setSize(picture.size);
    if (picture.state !== before.state) this.engine.setState(picture.state);
    this.painter.refresh(picture, inks, sheet);
    this.painter.draw(this.engine.frame());
    this.ask();
  }

  /** The engine's clock is brought to now first, so a rest that an input ends counts in full. */
  input([name, ...values]: FaceInput): void {
    this.catchUp(performance.now());
    (this.engine[name] as (...values: readonly unknown[]) => void)(...values);
    this.ask();
  }

  pause(paused: boolean): void {
    if (this.paused === paused) return;
    this.paused = paused;
    if (paused && this.begun) this.halt();
    else this.ask();
  }

  stop(): void {
    this.paused = true;
    this.halt();
  }

  private halt(): void {
    cancelAnimationFrame(this.frame);
    clearTimeout(this.timer);
    this.frame = 0;
    this.timer = undefined;
  }

  private ask(): void {
    if (!this.begun || this.paused || this.frame !== 0) return;
    clearTimeout(this.timer);
    this.timer = undefined;
    this.frame = requestAnimationFrame(this.tick);
  }

  private catchUp(now: number): void {
    if (!this.begun || now <= this.last) return;
    this.engine.advance(now - this.last);
    this.last = now;
  }

  private readonly tick = (frameTime: number): void => {
    this.frame = 0;
    const gap = 1000 / (faceSizeRule(this.picture.size).fps || 30);
    // After a timer the browser may hand out the frame it has just missed, whose time is in the past.
    const now = gap > 20 ? performance.now() : frameTime;
    // A screen faster than the face's own rate skips its extra frames.
    if (now - this.last < gap - 6 && this.engine.nextWakeMs() === 0 && now > this.last) {
      this.ask();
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
    // Below 60 frames per second a timer waits out the frames between.
    const wait = rest > 0 ? rest : gap > 20 ? gap - 4 : 0;
    if (wait <= 16) this.ask();
    else {
      this.timer = setTimeout(() => {
        this.timer = undefined;
        this.ask();
      }, wait);
    }
  };
}
