// GOAT as the guide of the first run (PRD 2026-12-23-bot-face-3d, section 3.6). The shell tells it what the flow does,
// and it tells the face where to look and what to play. The flow never waits for it: a step that ends drops what the face
// had still to do.
import { type FaceTarget, lookFace, playFace } from "../face/faceStage.ts";
import { markMotionDelta } from "../motion/motionClock.ts";

export interface WelcomeProgress {
  /** 0 greeting, 1 name, 2 machines, 3 agents and preferences, 4 ready. */
  readonly stage: number;
  /** The greeting is over its first moment asleep. */
  readonly awake: boolean;
  readonly failed: boolean;
  readonly machines: number;
  /** Connected agents, or null before the list is there. */
  readonly agents: number | null;
}

const WAKE_MS = 1450;
const NOD_MS = 850;
const HOP_MS = 900;
/** Long enough to read as attention, short enough to come back to the person. */
const LOOK_MS = 2200;

/**
 * Passes once, this long after someone begins to listen. A timer counts on when the system clock is set, and a listener
 * that leaves early starts it anew.
 */
export class Moment {
  private over = false;
  private readonly ms: number;

  constructor(ms: number) {
    this.ms = ms;
  }

  readonly passed = (): boolean => this.over;

  readonly subscribe = (listener: () => void): (() => void) => {
    if (this.over) return () => {};
    const timer = window.setTimeout(() => {
      this.over = true;
      listener();
    }, this.ms);
    return () => clearTimeout(timer);
  };
}

export class WelcomeFace {
  private before: WelcomeProgress | null = null;
  private mostAgents = 0;
  private mostMachines = 0;
  private readonly timers = new Set<number>();

  update(shell: HTMLElement | null, now: WelcomeProgress): void {
    const { before } = this;
    this.before = now;
    const content = shell?.querySelector(".welcome-content") ?? null;
    const play = (move: Parameters<typeof playFace>[1], after = 0) => this.after(after, () => playFace(shell, move));
    const look = (target: FaceTarget | null, after = 0) => {
      if (target !== null) this.after(after, () => lookFace(shell, target, LOOK_MS));
    };
    if (before === null || before.stage !== now.stage) {
      this.stop();
      const saved = before?.stage === 1 && now.stage === 2;
      if (saved) play("nod");
      if (now.stage === 1) look(content?.querySelector("input") ?? content, 300);
      else if (now.stage === 2 || now.stage === 3) look(content, saved ? NOD_MS : 300);
      // The finished face hops by itself. The spin is asked for, so a turn the person just made does not cancel it.
      else if (now.stage === 4) play("spin", HOP_MS + 200);
    }
    if (now.stage === 0 && now.awake && before !== null && !before.awake) play("hop", WAKE_MS);
    if (now.failed && before !== null && !before.failed) play("nod");
    // Something new on the screen wakes a page that rests, unless another window has the focus.
    const greet = (move: Parameters<typeof playFace>[1]) => {
      markMotionDelta();
      play(move);
    };
    // A machine that reconnects, or a check that runs again, looks new for a moment, so only a new high counts.
    if (now.stage === 2 && before !== null && now.machines > this.mostMachines) greet("hop");
    this.mostMachines = Math.max(this.mostMachines, now.machines);
    const agents = now.agents ?? 0;
    if (now.stage === 3 && before !== null && before.agents !== null && agents > this.mostAgents) greet("nod");
    this.mostAgents = Math.max(this.mostAgents, agents);
  }

  /** The person writes in a field of the flow. */
  follow(shell: HTMLElement | null, field: EventTarget): void {
    if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) lookFace(shell, field);
  }

  stop(): void {
    for (const timer of this.timers) clearTimeout(timer);
    this.timers.clear();
  }

  private after(ms: number, run: () => void): void {
    if (ms === 0) {
      run();
      return;
    }
    const timer = window.setTimeout(() => {
      this.timers.delete(timer);
      run();
    }, ms);
    this.timers.add(timer);
  }
}
