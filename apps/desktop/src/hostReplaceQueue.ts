import type { ReplaceOutcome } from "./hostSupervisorContract.ts";

export interface HostReplaceQueueDeps {
  readonly replace: (ownerId: string, stillWanted: () => boolean) => Promise<ReplaceOutcome>;
  readonly attachedPid: () => number | null;
  readonly onQueued: (queued: boolean) => void;
  readonly retryMs: number;
  readonly goneMs: number;
}

export class HostReplaceQueue {
  readonly #deps: HostReplaceQueueDeps;
  #timer: ReturnType<typeof setTimeout> | null = null;
  #cancel: (() => void) | null = null;

  constructor(deps: HostReplaceQueueDeps) {
    this.#deps = deps;
  }

  queue(ownerId: string, retryRefusal: boolean): Promise<ReplaceOutcome> {
    this.cancel();
    const { replace, attachedPid, onQueued, retryMs, goneMs } = this.#deps;
    return new Promise((resolve) => {
      let refusedOnce = false;
      const cancel = () => {
        if (this.#timer !== null) clearTimeout(this.#timer);
        this.#timer = null;
        this.#cancel = null;
        onQueued(false);
        resolve({ kind: "refused", reason: "cancelled." });
      };
      const attempt = () => {
        this.#timer = null;
        const waitedFor = attachedPid();
        void replace(ownerId, () => this.#cancel === cancel).then((outcome) => {
          if (this.#cancel !== cancel) return;
          let again = outcome.kind === "busy" ? retryMs : null;
          if (outcome.kind === "refused") {
            if (waitedFor === null || attachedPid() !== waitedFor) return cancel();
            if (outcome.transient) again = retryMs;
            else if (retryRefusal && !refusedOnce) {
              // A host on its way out fails the proof before the attached watch notices: look once
              // more before telling the person it cannot be restarted.
              refusedOnce = true;
              again = goneMs;
            }
          } else {
            refusedOnce = false;
          }
          if (again !== null) {
            this.#timer = setTimeout(attempt, again);
            return;
          }
          this.#cancel = null;
          onQueued(false);
          resolve(outcome);
        });
      };
      this.#cancel = cancel;
      onQueued(true);
      attempt();
    });
  }

  cancel(): void {
    this.#cancel?.();
  }
}
