// One download per pack and window, shared by every open document. Closing a document does not stop it; Cancel does.
import { visibleInterval } from "../lib/visibleInterval.ts";
import type { OfficePackBlobs } from "./officePackFiles.ts";
import type { OfficePackReply, OfficePackRequest } from "./officePackProtocol.ts";
import type { OfficePackId } from "./officePacks.ts";
import type { OfficePackFailureCode } from "./officePackStore.ts";

export type OfficePackSnapshot =
  /** Looking at what is stored. Usually a few milliseconds, so it shows the plain loading state. */
  | { readonly status: "checking" }
  | { readonly status: "downloading"; readonly receivedBytes: number; readonly totalBytes: number }
  | { readonly status: "stopped" }
  | { readonly status: "error"; readonly code: OfficePackFailureCode }
  | { readonly status: "ready"; readonly files: OfficePackBlobs; readonly saved: boolean };

export interface OfficePackSession {
  subscribe(listener: () => void): () => void;
  snapshot(): OfficePackSnapshot;
  cancel(): void;
  retry(): void;
  /** An engine found a stored file that is not the pinned one. */
  reportDamaged(): void;
}

/**
 * How long a worker may say nothing. A blocked worker cannot run a timer of its own, so the page watches. Longer than the worker's
 * own limits, 30 s for the server and 20 s for a storage step (officePackStore.ts), because those know the reason. A window that
 * waits gives the first one time to be ended before it.
 */
const SILENT_MS = { working: 45_000, waiting: 75_000 };

export function createOfficePackSession(
  pack: OfficePackId,
  createWorker: () => Worker,
  silentMs: typeof SILENT_MS = SILENT_MS,
): OfficePackSession {
  let snapshot: OfficePackSnapshot = { status: "checking" };
  let worker: Worker | null = null;
  let recheck = false;
  // Set by a freeze and kept until the app starts again. A frozen worker can keep its lock even after its end.
  let withoutStorage = false;
  let stopWatch = () => {};
  const listeners = new Set<() => void>();
  const publish = (next: OfficePackSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };
  const stop = () => {
    stopWatch();
    worker?.terminate();
    worker = null;
  };
  const start = () => {
    if (worker) return;
    const active = createWorker();
    worker = active;
    const settle = (next: OfficePackSnapshot) => {
      if (worker !== active) return;
      stop();
      publish(next);
    };
    // Counts short ticks, so that a sleeping computer, a busy page or a hidden window does not use up the time.
    const tickMs = silentMs.working / 45;
    let silent = 0;
    let limit = silentMs.working;
    stopWatch = visibleInterval(() => {
      silent += tickMs;
      if (silent < limit) return;
      withoutStorage = true;
      settle({ status: "error", code: "office-pack-interrupted" });
    }, tickMs);
    active.addEventListener("message", (event: MessageEvent<OfficePackReply>) => {
      if (worker !== active) return;
      const message = event.data;
      silent = 0;
      limit = message.type === "waiting" ? silentMs.waiting : silentMs.working;
      if (message.type === "working" || message.type === "waiting") return;
      if (message.type === "progress") {
        publish({ status: "downloading", receivedBytes: message.receivedBytes, totalBytes: message.totalBytes });
      } else if (message.type === "ready") {
        recheck = false;
        settle({ status: "ready", files: message.files, saved: message.saved });
      } else {
        settle({ status: "error", code: message.code });
      }
    });
    active.addEventListener("error", () => settle({ status: "error", code: "office-pack-interrupted" }));
    active.postMessage({ pack, recheck, withoutStorage } satisfies OfficePackRequest);
  };

  return {
    subscribe(listener) {
      listeners.add(listener);
      if (snapshot.status === "checking") start();
      return () => void listeners.delete(listener);
    },
    snapshot: () => snapshot,
    cancel() {
      if (!worker) return;
      // What arrived stays in the folder, so the next try continues from there.
      stop();
      publish({ status: "stopped" });
    },
    retry() {
      if (worker) return;
      publish({ status: "checking" });
      start();
    },
    reportDamaged() {
      if (snapshot.status !== "ready") return;
      recheck = true;
      publish({ status: "error", code: "office-pack-damaged" });
    },
  };
}

const sessions = new Map<OfficePackId, OfficePackSession>();

export function officePackSession(pack: OfficePackId): OfficePackSession {
  let session = sessions.get(pack);
  if (!session) {
    session = createOfficePackSession(
      pack,
      () => new Worker(new URL("./officePack.worker.ts", import.meta.url), { type: "module" }),
    );
    sessions.set(pack, session);
  }
  return session;
}
