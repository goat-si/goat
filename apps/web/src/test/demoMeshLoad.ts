import { blankCard, type FakeHost, type FakeWorld } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";

// Q5 goat2_ts_web_perf (docs/lanes/goat2_ts_web_perf.md): mesh-30's renderer load in the browser harness, without the
// Rust fake host. The same world as goat2-parity's mesh30 (crates/goat2-parity/src/mesh30/world.rs): 10,000 cards on
// 30 machines, a third running, a few needing you per machine, and its churn: each tick changes status, title,
// excerpt and times of distinct cards (500 a second, in 16 ms batches by default).

export const MESH_MACHINES = 30;
export const MESH_CARDS = 10_000;
export const MESH_NEEDS_YOU_PER_MACHINE = 2;

const machineOf = (m: number) => ({ nodeId: "mesh30-machine-" + String(m + 1).padStart(2, "0"), name: "Machine " + String(m + 1).padStart(2, "0") });
export const meshCardId = (m: number, n: number) => "mesh30-" + String(m + 1).padStart(2, "0") + "-" + String(n + 1).padStart(4, "0");

/** Adds the mesh cards to the world (relayed cards: each has its machine). */
export function withMeshLoad(world: FakeWorld, { cards = MESH_CARDS, machines = MESH_MACHINES, now = Date.now() }: { cards?: number; machines?: number; now?: number } = {}): FakeWorld {
  const at = new Date(now).toISOString();
  for (let m = 0; m < machines; m++) {
    const share = Math.floor(cards / machines) + (m < cards % machines ? 1 : 0);
    for (let n = 0; n < share; n++) {
      const id = meshCardId(m, n);
      const needsYou = n < MESH_NEEDS_YOU_PER_MACHINE;
      const status = needsYou ? "needs_you" as const : n % 3 === 0 ? "idle" as const : n % 3 === 1 ? "running" as const : "queued" as const;
      const card: ThreadCard = {
        ...blankCard(id, "user", "Machine " + String(m + 1).padStart(2, "0") + " thread " + String(n + 1).padStart(4, "0"), at, { botId: null, parent: null, model: "gpt-5", cwd: "/mesh30/machine-" + String(m + 1).padStart(2, "0") }),
        status, machine: machineOf(m), lastActivityAt: at, appliedSeq: 1,
        ...(needsYou ? { needsYou: { kind: "question", summary: "Machine " + (m + 1) + " asks a question" }, needsYouAt: at, openAsks: 1 } : {}),
      } as ThreadCard;
      world.threads[id] = { card, lines: [] };
    }
  }
  return world;
}

type Internals = { touch(t: unknown, patch: Partial<ThreadCard>): void; world: FakeWorld };

/** mesh-30's churn: perSecond card changes in batches every batchMs, never on a card that needs you. Returns stop(). */
export function meshChurn(fake: FakeHost, { perSecond = 500, batchMs = 16, seed = 1 }: { perSecond?: number; batchMs?: number; seed?: number } = {}): () => number {
  const internals = fake as unknown as Internals;
  const pool = Object.values(internals.world.threads).filter((t) => t.card.machine && t.card.status !== "needs_you");
  let state = seed >>> 0;
  const random = () => { state = (state * 1664525 + 1013904223) >>> 0; return state / 2 ** 32; };
  const revisions = new Map<string, number>();
  let sent = 0;
  const started = performance.now();
  const statuses = ["idle", "running", "queued"] as const;
  // Paced by the wall clock, as a host sends whatever the page does: a late batch carries every change owed since.
  const timer = setInterval(() => {
    const now = new Date().toISOString();
    const due = Math.floor(((performance.now() - started) / 1000) * perSecond);
    for (; sent < due; ) {
      const t = pool[Math.floor(random() * pool.length)];
      if (t === undefined) return;
      const revision = (revisions.get(t.card.id) ?? 0) + 1;
      revisions.set(t.card.id, revision);
      const current = statuses.indexOf(t.card.status as (typeof statuses)[number]);
      const next = statuses[(Math.max(0, current) + 1 + Math.floor(random() * 2)) % 3] ?? "idle";
      const base = t.card.title.replace(/ r\d+$/, "");
      internals.touch(t, { status: next, title: base + " r" + revision, latestAnswerExcerpt: "Revision " + revision + ".", lastActivityAt: now });
      sent += 1;
    }
  }, batchMs);
  return () => { clearInterval(timer); return sent; };
}

