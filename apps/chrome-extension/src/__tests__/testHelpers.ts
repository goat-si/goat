// Deterministic fake clock and in-memory storage helpers for unit tests.

import type { KeyValueStorage } from "../auth.ts";
import type { ClockAdapter } from "../nativePort.ts";

interface ScheduledTask {
  readonly id: number;
  readonly fn: () => void;
  dueMonoMs: number;
  readonly intervalMs: number | null;
  cancelled: boolean;
}

export class FakeClock implements ClockAdapter {
  private wallMs: number;
  private monoMs: number;
  private nextId = 1;
  private readonly tasks = new Map<number, ScheduledTask>();

  constructor(initialWallMs: number = 1_796_970_000_000, initialMonoMs: number = 0) {
    this.wallMs = initialWallMs;
    this.monoMs = initialMonoMs;
  }

  wallNow(): number {
    return this.wallMs;
  }

  monoNow(): number {
    return this.monoMs;
  }

  // discipline-allow: test-fixed-sleep FakeClock implements ClockAdapter.setTimeout virtually in memory with zero real sleeping
  setTimeout(fn: () => void, ms: number): ReturnType<typeof setTimeout> {
    const id = this.nextId++;
    this.tasks.set(id, {
      id,
      fn,
      dueMonoMs: this.monoMs + Math.max(0, ms),
      intervalMs: null,
      cancelled: false,
    });
    return id as unknown as ReturnType<typeof setTimeout>;
  }

  clearTimeout(id: ReturnType<typeof setTimeout>): void {
    const numId = id as unknown as number;
    const task = this.tasks.get(numId);
    if (task) {
      task.cancelled = true;
      this.tasks.delete(numId);
    }
  }

  setInterval(fn: () => void, ms: number): ReturnType<typeof setInterval> {
    const id = this.nextId++;
    const step = Math.max(1, ms);
    this.tasks.set(id, {
      id,
      fn,
      dueMonoMs: this.monoMs + step,
      intervalMs: step,
      cancelled: false,
    });
    return id as unknown as ReturnType<typeof setInterval>;
  }

  clearInterval(id: ReturnType<typeof setInterval>): void {
    this.clearTimeout(id as unknown as ReturnType<typeof setTimeout>);
  }

  jumpWall(deltaMs: number): void {
    this.wallMs += deltaMs;
  }

  advance(deltaMs: number): void {
    const targetMono = this.monoMs + deltaMs;
    while (true) {
      let earliest: ScheduledTask | undefined;
      for (const task of this.tasks.values()) {
        if (task.cancelled || task.dueMonoMs > targetMono) continue;
        if (!earliest || task.dueMonoMs < earliest.dueMonoMs) {
          earliest = task;
        }
      }
      if (!earliest) break;
      const step = earliest.dueMonoMs - this.monoMs;
      this.monoMs = earliest.dueMonoMs;
      this.wallMs += step;
      if (earliest.intervalMs !== null) {
        earliest.dueMonoMs += earliest.intervalMs;
      } else {
        this.tasks.delete(earliest.id);
      }
      earliest.fn();
    }
    const remaining = targetMono - this.monoMs;
    this.monoMs = targetMono;
    this.wallMs += remaining;
  }

  async advanceAsync(deltaMs: number, microtaskFlushes: number = 10): Promise<void> {
    const targetMono = this.monoMs + deltaMs;
    while (true) {
      for (let i = 0; i < microtaskFlushes; i++) {
        await Promise.resolve();
      }
      let earliest: ScheduledTask | undefined;
      for (const task of this.tasks.values()) {
        if (task.cancelled || task.dueMonoMs > targetMono) continue;
        if (!earliest || task.dueMonoMs < earliest.dueMonoMs) {
          earliest = task;
        }
      }
      if (!earliest) break;
      const step = earliest.dueMonoMs - this.monoMs;
      this.monoMs = earliest.dueMonoMs;
      this.wallMs += step;
      if (earliest.intervalMs !== null) {
        earliest.dueMonoMs += earliest.intervalMs;
      } else {
        this.tasks.delete(earliest.id);
      }
      earliest.fn();
    }
    const remaining = targetMono - this.monoMs;
    this.monoMs = targetMono;
    this.wallMs += remaining;
    for (let i = 0; i < microtaskFlushes; i++) {
      await Promise.resolve();
    }
  }
}

export class MemoryStorage implements KeyValueStorage {
  private readonly data = new Map<string, unknown>();

  async get(keys: string[]): Promise<Record<string, unknown>> {
    const out: Record<string, unknown> = {};
    for (const k of keys) {
      if (this.data.has(k)) {
        out[k] = this.data.get(k);
      }
    }
    return out;
  }

  async set(items: Record<string, unknown>): Promise<void> {
    for (const [k, v] of Object.entries(items)) {
      this.data.set(k, v);
    }
  }

  snapshot(): Record<string, unknown> {
    return Object.fromEntries(this.data.entries());
  }
}
