// Small calculations both engines share. Only sin, cos, sqrt and atan2 come from the platform.
import type { RigSpring, RigTrack } from "./rig.ts";

export const RAD = Math.PI / 180;

export const clamp = (value: number, low: number, high: number): number =>
  value < low ? low : value > high ? high : value;

/** Input from outside: anything that is not a finite number counts as 0. */
export const finite = (value: number): number => (Number.isFinite(value) ? value : 0);

/** Nearest whole number, halves up, also below zero. Math.round and Rust's round differ there. */
export const nearest = (value: number): number => Math.floor(value + 0.5);

/** The same angle between -180 and 180. */
export const wrapDegrees = (value: number): number => value - 360 * Math.floor((value + 180) / 360);

/** The value of a track at a time in seconds. */
export function trackAt(track: RigTrack, time: number): number {
  if (time <= track[0]!) return track[1]!;
  for (let i = 2; i < track.length; i += 2) {
    if (time > track[i]!) continue;
    const share = (time - track[i - 2]!) / (track[i]! - track[i - 2]!);
    return track[i - 1]! + (track[i + 1]! - track[i - 1]!) * share * share * (3 - 2 * share);
  }
  return track[track.length - 1]!;
}

/** FNV-1a (32 bit) over the UTF-16 units of a bot id, and 1 when that gives 0. */
export function hashSeed(seed: string): number {
  let hash = 2166136261;
  for (let i = 0; i < seed.length; i++) hash = Math.imul(hash ^ seed.charCodeAt(i), 16777619);
  return hash >>> 0 || 1;
}

/** Multiplicative generator modulo 2^31 - 1. Every product stays below 2^53, so it is exact in both languages. */
export class Random {
  private seed: number;
  constructor(seed: number) {
    this.seed = seed;
  }
  between(low: number, high: number): number {
    this.seed = (this.seed * 16807) % 2147483647;
    return low + ((high - low) * this.seed) / 2147483647;
  }
}

/** A value that follows its target like a damped spring. */
export class Spring {
  at: number;
  target: number;
  speed = 0;
  private readonly frequency: number;
  private readonly damping: number;
  /** Closer than this to the target, and slow, counts as arrived. */
  private readonly near: number;

  constructor(spring: RigSpring, at: number, near: number) {
    this.frequency = spring[0];
    this.damping = spring[1];
    this.at = this.target = at;
    this.near = near;
  }

  step(seconds: number): void {
    const w = this.frequency;
    this.speed += (-2 * this.damping * w * this.speed - w * w * (this.at - this.target)) * seconds;
    this.at += this.speed * seconds;
  }

  get settled(): boolean {
    return Math.abs(this.at - this.target) < this.near && Math.abs(this.speed) < this.near * 10;
  }

  /** Jumps to a value and stays there. */
  place(at: number): void {
    this.at = this.target = at;
    this.speed = 0;
  }
}
