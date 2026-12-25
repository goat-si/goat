// A release can reach machines step by step: its signed feed carries rollout { from, until } and each machine takes the update
// at its own moment in between (scripts/release/desktop-feed.ts writes the window). The moment comes from a random seed kept on
// this machine and the version, so it never moves between checks and differs per release. Nothing about it is sent anywhere.
import { createHash, randomUUID } from "node:crypto";
import { readFile } from "node:fs/promises";
import { homedir, hostname } from "node:os";
import { join } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { writeFileAtomic } from "./writeFileAtomic.ts";

export interface FeedRollout {
  readonly fromMs: number;
  readonly untilMs: number;
}

/** As scripts/release/desktop-feed.ts MAX_DESKTOP_ROLLOUT_MS: a longer window is a mistake that would strand machines. */
const MAX_ROLLOUT_MS = 30 * 24 * 60 * 60 * 1000;
const SEED_RE = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/u;

function instant(raw: unknown): number {
  const ms = typeof raw === "string" ? Date.parse(raw) : Number.NaN;
  if (!Number.isFinite(ms) || new Date(ms).toISOString() !== raw) throw new UpdateDiagnostic("updateRolloutInvalid");
  return ms;
}

/** The feed's window, or null when it has none. Anything but a well-formed window fails the check. */
export function parseFeedRollout(raw: unknown): FeedRollout | null {
  if (raw === undefined) return null;
  if (typeof raw !== "object" || raw === null || Object.keys(raw).sort().join() !== "from,until") {
    throw new UpdateDiagnostic("updateRolloutInvalid");
  }
  const { from, until } = raw as Record<string, unknown>;
  const fromMs = instant(from);
  const untilMs = instant(until);
  if (untilMs <= fromMs || untilMs - fromMs > MAX_ROLLOUT_MS) throw new UpdateDiagnostic("updateRolloutInvalid");
  return { fromMs, untilMs };
}

/** This machine's place in line for a version, from 0 (first) to just under 1 (last). */
export function rolloutBucket(seed: string, version: string): number {
  return createHash("sha256").update(seed).update("\0").update(version).digest().readUIntBE(0, 6) / 2 ** 48;
}

export function isRolloutOpen(rollout: FeedRollout | null, bucket: number, nowMs: number): boolean {
  return rollout === null || nowMs >= rollout.fromMs + bucket * (rollout.untilMs - rollout.fromMs);
}

/**
 * This machine's seed: random, written once. Where it can be neither read nor written it is a hash of the host name and home
 * folder instead, which is as stable, so such a machine still gets a new place in line with every release.
 */
export function createRolloutSeed(updatesDir: string): () => Promise<string> {
  const file = join(updatesDir, "rollout-seed");
  return async () => {
    const kept = (await readFile(file, "utf8").catch(() => "")).trim();
    if (SEED_RE.test(kept)) return kept;
    const seed = randomUUID();
    try {
      await writeFileAtomic(file, seed + "\n");
      return seed;
    } catch {
      return createHash("sha256").update(hostname()).update("\0").update(homedir()).digest("hex");
    }
  };
}
