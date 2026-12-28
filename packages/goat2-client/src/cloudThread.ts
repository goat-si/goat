// Parity-Pair: crates/goat2-client-core/src/domains/cloud_agents/thread.rs
// A cloud session as a row among the threads: its key, its status, and where it stands in Priority. The rules are those of a thread. A
// session is no thread on its host, so what a person did with its row (CloudThreadMarks) is kept on their device.
import type { CloudAgentSessionState } from "@goat2/contracts-rs";

/** A thread's own status names (ThreadStatus). */
export type CloudThreadStatus = "queued" | "running" | "needs_you" | "failed" | "idle";

export interface CloudThreadMarks {
  readonly visitedAt?: string | null;
  /** The person marked the row as unread. */
  readonly unread?: boolean;
}

export interface CloudThread {
  readonly key: string;
  readonly status: CloudThreadStatus;
  readonly unread: boolean;
  /** 0: waits for the person. 1: works. 2: has something unread. null: not in Priority. */
  readonly rank: 0 | 1 | 2 | null;
  /** Priority's order within a rank. A look at the provider never moves it. */
  readonly promptedAt: string;
}

const PREFIX = "cloud:";
const LOCAL = "local";

/** The row's key. The parts cannot run into each other, because no id of a machine or a session holds a colon. */
export const cloudThreadKey = (nodeId: string | null, sessionId: string): string => PREFIX + (nodeId ?? LOCAL) + ":" + sessionId;

export function cloudThreadKeyParts(key: string): { readonly nodeId: string | null; readonly sessionId: string } | null {
  if (!key.startsWith(PREFIX)) return null;
  const at = key.indexOf(":", PREFIX.length);
  if (at < 0 || at === key.length - 1) return null;
  const node = key.slice(PREFIX.length, at);
  return { nodeId: node === LOCAL ? null : node, sessionId: key.slice(at + 1) };
}

const STATUS: Readonly<Record<string, CloudThreadStatus>> = {
  submitting: "queued", booting: "running", running: "running", waiting_input: "needs_you", budget_paused: "needs_you", unknown: "needs_you", failed: "failed",
};
/** A state the provider does not tell, or a newer one, asks nothing of a person. */
export const cloudThreadStatus = (lifecycle: string): CloudThreadStatus => (Object.hasOwn(STATUS, lifecycle) ? STATUS[lifecycle] ?? "idle" : "idle");

const millis = (at: string | null | undefined): number => Date.parse(at ?? "");

export function cloudThread(session: Pick<CloudAgentSessionState, "id" | "lifecycle" | "createdAt" | "lastPromptAt" | "completedAt">, nodeId: string | null, marks: CloudThreadMarks = {}): CloudThread {
  const status = cloudThreadStatus(session.lifecycle);
  const promptedAt = session.lastPromptAt ?? session.createdAt;
  // Whoever sends a message has seen what came before it.
  const seen = [marks.visitedAt, promptedAt].map(millis).filter(Number.isFinite);
  const ended = millis(session.completedAt);
  const finished = status === "failed" || status === "idle";
  const unread = finished && (marks.unread === true || (Number.isFinite(ended) && seen.length > 0 && ended > Math.max(...seen)));
  return {
    key: cloudThreadKey(nodeId, session.id), status, unread, promptedAt,
    rank: status === "needs_you" ? 0 : status === "queued" || status === "running" ? 1 : unread ? 2 : null,
  };
}
