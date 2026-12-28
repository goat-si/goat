// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import * as Schema from "effect/Schema";
import { isPreviewError, PreviewError, type PreviewFailure } from "./previewFailure";

/** What one method takes and returns. */
export type Method<Input, Output> = { readonly input: Input; readonly output: Output };

/** A worker's methods by name. */
export type Methods = { readonly [name: string]: Method<unknown, unknown> };

type Request = {
  readonly id: number;
  readonly method: string;
  readonly key?: string | undefined;
  readonly input: unknown;
};

/** Withdraws a call whose caller aborted it. */
type Cancel = { readonly cancel: number };

type Response =
  /** `transferred` lists the objects the reply moved, so a reply nobody waits for can close its bitmaps. */
  | {
      readonly id: number;
      readonly ok: true;
      readonly value: unknown;
      readonly transferred: readonly Transferable[];
    }
  | ({
      readonly id: number;
      readonly ok: false;
      readonly superseded: boolean;
    } & PreviewFailure);

/** A value a method returns with the buffers to move to the caller rather than copy. */
export class Transfer<T> {
  readonly value: T;
  readonly transfer: readonly Transferable[];

  constructor(value: T, transfer: readonly Transferable[]) {
    this.value = value;
    this.transfer = transfer;
  }
}

/** A call that a newer call with the same key replaced before it ran. */
export class SupersededError extends Schema.TaggedError<SupersededError>()("SupersededError", {
  message: Schema.String,
}) {}

/** A call made after the worker failed or was closed, or pending when that happened. */
class WorkerClosedError extends Schema.TaggedError<WorkerClosedError>()("WorkerClosedError", {
  message: Schema.String,
}) {}

type CallOptions = {
  /** A newer call with the same key replaces this one while it waits to run. */
  readonly key?: string;
  /** Buffers to move to the worker rather than copy, such as the file's bytes or a transferred canvas. */
  readonly transfer?: readonly Transferable[];
  /** Drops the reply and a call still queued; a call that has started sees its handler's signal abort. */
  readonly signal?: AbortSignal;
};

type Pending = {
  readonly settle: (response: Response) => void;
  readonly reject: (error: Error) => void;
};

type ClientState = { next: number; failure: Error | undefined };

/** The window's end: starts the worker and calls its methods. */
export function createWorkerClient<M extends Methods>(worker: Worker) {
  const pending = new Map<number, Pending>();
  const state: ClientState = { next: 0, failure: undefined };
  /** One per call until the worker answers it, an aborted call included: only the answer shows that the worker still runs. */
  const deadlines = new Map<number, ReturnType<typeof setTimeout>>();
  const answered = (id: number) => {
    clearTimeout(deadlines.get(id));
    deadlines.delete(id);
  };

  const fail = (error: Error) => {
    state.failure ??= error;
    deadlines.forEach((deadline) => clearTimeout(deadline));
    deadlines.clear();
    pending.forEach((call) => call.reject(error));
    pending.clear();
    worker.terminate();
  };

  worker.addEventListener("message", (event: MessageEvent<Response>) => {
    answered(event.data.id);
    const call = pending.get(event.data.id);

    if (!call) {
      if (event.data.ok) closeBitmaps(event.data.transferred);
      return;
    }

    pending.delete(event.data.id);
    call.settle(event.data);
  });

  worker.addEventListener("error", (event) =>
    fail(
      event.message
        ? new WorkerClosedError({ message: event.message })
        : new PreviewError({ code: "office-engine-stopped" }),
    ),
  );
  worker.addEventListener("messageerror", () =>
    fail(new PreviewError({ code: "office-engine-unreadable" })),
  );

  return {
    call<K extends keyof M & string>(
      method: K,
      input: M[K]["input"],
      options: CallOptions = {},
    ): Promise<M[K]["output"]> {
      if (state.failure) return Promise.reject(state.failure);

      if (options.signal?.aborted) {
        return Promise.reject(new WorkerClosedError({ message: "The call was aborted" }));
      }

      const id = ++state.next;

      return new Promise<M[K]["output"]>((resolve, reject) => {
        deadlines.set(
          id,
          setTimeout(() => fail(new PreviewError({ code: "office-timeout" })), 30_000),
        );
        const abort = () => {
          pending.delete(id);
          reject(new WorkerClosedError({ message: "The call was aborted" }));
          worker.postMessage({ cancel: id } satisfies Cancel, []);
        };

        options.signal?.addEventListener("abort", abort, { once: true });
        pending.set(id, {
          settle: (response) => {
            options.signal?.removeEventListener("abort", abort);

            if (!response.ok) {
              return reject(
                response.superseded
                  ? new SupersededError({ message: response.message })
                  : response.code
                    ? new PreviewError({ code: response.code })
                    : new Error(response.message),
              );
            }

            // SAFETY: the worker answers each id with the output of the method that id called.
            resolve(response.value as M[K]["output"]);
          },
          reject: (error) => {
            options.signal?.removeEventListener("abort", abort);
            reject(error);
          },
        });
        worker.postMessage({ id, method, key: options.key, input } satisfies Request, [
          ...(options.transfer ?? []),
        ]);
      });
    },
    /** Whether the worker stopped answering, so every call fails. */
    failed: () => state.failure !== undefined,
    /** Stops the worker, which frees its engine's memory, and fails every pending call. */
    close() {
      fail(new WorkerClosedError({ message: "The Office engine was closed" }));
    },
  };
}

type ServerState = {
  running: boolean;
  current: { readonly id: number; readonly controller: AbortController } | undefined;
};

/**
 * The worker's end: runs calls one at a time, in order, letting messages through between them.
 * `intact` runs after each call and fails it by throwing, whatever the call itself answered.
 */
export function serveWorker<M extends Methods>(
  handlers: {
    readonly [K in keyof M]: (
      input: M[K]["input"],
      signal: AbortSignal,
    ) =>
      | M[K]["output"]
      | Transfer<M[K]["output"]>
      | Promise<M[K]["output"] | Transfer<M[K]["output"]>>;
  },
  intact: () => void,
) {
  const queue: Request[] = [];
  const state: ServerState = { running: false, current: undefined };

  const reply = (response: Response, transfer: readonly Transferable[] = []) =>
    self.postMessage(response, { transfer: [...transfer] });

  /** The caller is gone, but its time limit runs until it hears that the call is over. */
  const confirmAborted = (id: number) =>
    reply({ id, ok: false, superseded: true, message: "The call was aborted" });

  const run = async () => {
    if (state.running) return;
    state.running = true;

    while (queue.length > 0) {
      await new Promise((resolve) => setTimeout(resolve));

      const request = queue.shift();
      if (!request) break;

      const handler = handlers[request.method];
      const controller = new AbortController();
      state.current = { id: request.id, controller };

      if (!handler) {
        reply({
          id: request.id,
          ok: false,
          superseded: false,
          message: `Unknown method ${request.method}`,
        });
        continue;
      }

      // SAFETY: the client sends each method the input its `Methods` entry declares.
      const input = request.input as never;

      await Promise.resolve()
        .then(() => handler(input, controller.signal))
        .then(
          (result) => {
            try {
              intact();
            } catch (cause) {
              if (result instanceof Transfer) closeBitmaps(result.transfer);
              throw cause;
            }
            return result;
          },
          (cause: unknown) => {
            intact();
            throw cause;
          },
        )
        .then(
          (result) => {
            const transfer = result instanceof Transfer ? result.transfer : [];
            if (controller.signal.aborted) {
              closeBitmaps(transfer);
              return confirmAborted(request.id);
            }

            reply(
              {
                id: request.id,
                ok: true,
                value: result instanceof Transfer ? result.value : result,
                transferred: transfer,
              },
              transfer,
            );
          },
          (cause: unknown) => {
            if (controller.signal.aborted) return confirmAborted(request.id);

            reply({
              id: request.id,
              ok: false,
              superseded: false,
              ...(isPreviewError(cause)
                ? { code: cause.code, message: cause.code }
                : { message: cause instanceof Error ? cause.message : String(cause) }),
            });
          },
        );
    }

    state.running = false;
    state.current = undefined;
  };

  self.addEventListener("message", (event: MessageEvent<Request | Cancel>) => {
    if ("cancel" in event.data) {
      const id = event.data.cancel;
      const queued = queue.findIndex((request) => request.id === id);
      if (queued !== -1) {
        queue.splice(queued, 1);
        confirmAborted(id);
      }
      if (state.current?.id === id) state.current.controller.abort();
      return;
    }

    const key = event.data.key;
    const replaced = key === undefined ? -1 : queue.findIndex((request) => request.key === key);
    if (replaced !== -1) {
      const [old] = queue.splice(replaced, 1);
      if (old) {
        reply({ id: old.id, ok: false, superseded: true, message: "Replaced by a newer call" });
      }
    }

    queue.push(event.data);
    void run();
  });
}

function closeBitmaps(transfer: readonly Transferable[]) {
  transfer.forEach((item) => {
    if (item instanceof ImageBitmap) item.close();
  });
}
