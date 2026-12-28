// One download per pack and window, shared by every open document. Closing a document does not stop it; Cancel does.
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

export function createOfficePackSession(pack: OfficePackId, createWorker: () => Worker): OfficePackSession {
  let snapshot: OfficePackSnapshot = { status: "checking" };
  let worker: Worker | null = null;
  let recheck = false;
  const listeners = new Set<() => void>();
  const publish = (next: OfficePackSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };
  const stop = () => {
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
    active.addEventListener("message", (event: MessageEvent<OfficePackReply>) => {
      if (worker !== active) return;
      const message = event.data;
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
    active.postMessage({ pack, recheck } satisfies OfficePackRequest);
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
