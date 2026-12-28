import "~/i18n/groups/office";
import { webT } from "~/timeline/webI18n";
import { previewMaxBytes, type DocumentKind, type OfficeWorkerResult } from "./officePreviewProtocol";
import { PreviewError, previewDownloadFailure, type PreviewFailure } from "./previewFailure";
import { previewErrorText, previewFailureText } from "./previewFailureMessages";
import { readBoundedDocument } from "./readBoundedDocument";

export type OpenXmlPrepared = Extract<OfficeWorkerResult, { readonly bytes: ArrayBuffer }>;

export interface OpenXmlSessionSnapshot {
  readonly status: "loading" | "password" | "error" | "ready";
  readonly incorrectPassword: boolean;
  readonly error: string | null;
  readonly downloadTooLarge: PreviewFailure | null;
  readonly prepared: OpenXmlPrepared | null;
  readonly details: string;
}

export interface OpenXmlSessionDeps {
  readonly src: string;
  readonly kind: DocumentKind;
  readonly sizeBytes?: number | undefined;
  readonly allowLargeFile: boolean;
}

export interface OpenXmlSession {
  subscribe(listener: () => void): () => void;
  snapshot(): OpenXmlSessionSnapshot;
  submitPassword(password: string): void;
  setDetails(details: string): void;
  failRender(cause: unknown): void;
}

/** A download that brings nothing for this long has stopped. */
const DOWNLOAD_STALL_MS = 30_000;

export function createOpenXmlSession(deps: OpenXmlSessionDeps): OpenXmlSession {
  let snapshot: OpenXmlSessionSnapshot = {
    status: "loading",
    incorrectPassword: false,
    error: null,
    downloadTooLarge: null,
    prepared: null,
    details: "",
  };
  const listeners = new Set<() => void>();
  const publish = (next: OpenXmlSessionSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  let started = false;
  let controller: AbortController | null = null;
  let worker: Worker | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const stopPrepWorker = () => {
    clearTimeout(timer);
    timer = undefined;
    worker?.terminate();
    worker = null;
  };

  const teardown = () => {
    controller?.abort();
    controller = null;
    stopPrepWorker();
    started = false;
  };

  const fail = (cause: unknown, downloadFailure?: PreviewFailure | null) => {
    const message = previewErrorText(cause, webT("office.error.renderFailed"));
    controller?.abort();
    stopPrepWorker();
    publish({
      ...snapshot,
      status: "error",
      error: message,
      downloadTooLarge: downloadFailure ?? snapshot.downloadTooLarge,
    });
  };

  const startTimeout = () =>
    setTimeout(() => fail(new PreviewError({ code: "office-timeout" })), 30_000);

  const start = () => {
    if (started) return;
    started = true;
    const activeController = new AbortController();
    controller = activeController;
    const activeWorker = new Worker(new URL("./officePreview.worker.ts", import.meta.url), {
      type: "module",
    });
    worker = activeWorker;
    timer = deps.allowLargeFile ? undefined : startTimeout();

    activeWorker.addEventListener("error", () => {
      if (!activeController.signal.aborted) {
        fail(new PreviewError({ code: "office-viewer-load-failed" }));
      }
    });
    activeWorker.addEventListener("messageerror", () => {
      if (!activeController.signal.aborted) {
        fail(new PreviewError({ code: "office-viewer-unreadable" }));
      }
    });
    activeWorker.addEventListener("message", (event: MessageEvent<OfficeWorkerResult>) => {
      if (activeController.signal.aborted) return;
      clearTimeout(timer);
      timer = undefined;
      if (event.data.type === "password") {
        publish({
          ...snapshot,
          status: "password",
          incorrectPassword: event.data.incorrect,
        });
      } else if (event.data.type === "error") {
        fail(new Error(previewFailureText(event.data)));
      } else if ("bytes" in event.data) {
        stopPrepWorker();
        publish({
          ...snapshot,
          status: "ready",
          prepared: event.data,
          error: null,
          downloadTooLarge: null,
        });
      }
    });

    void readBoundedDocument(
      deps.src,
      activeController.signal,
      previewMaxBytes(deps.kind, deps.allowLargeFile),
      // "Load anyway" may take as long as data keeps arriving. Otherwise the 30 seconds above cover the download too.
      { sizeBytes: deps.sizeBytes, ...(deps.allowLargeFile ? { stallMs: DOWNLOAD_STALL_MS } : {}) },
    )
      .then((bytes) => {
        if (activeController.signal.aborted || worker !== activeWorker) return;
        if (timer === undefined) timer = startTimeout();
        activeWorker.postMessage({ type: "open", kind: deps.kind, bytes }, [bytes]);
      })
      .catch((cause: unknown) => {
        if (activeController.signal.aborted) return;
        fail(cause, previewDownloadFailure(cause));
      });
  };

  return {
    subscribe(listener) {
      listeners.add(listener);
      if (listeners.size === 1) start();
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          queueMicrotask(() => {
            if (listeners.size === 0) teardown();
          });
        }
      };
    },
    snapshot: () => snapshot,
    submitPassword(password) {
      if (!worker || controller?.signal.aborted) return;
      publish({ ...snapshot, status: "loading", incorrectPassword: false });
      timer = startTimeout();
      worker.postMessage({ type: "unlock", password }, []);
    },
    setDetails(details) {
      if (snapshot.details === details) return;
      publish({ ...snapshot, details });
    },
    failRender(cause) {
      if (snapshot.status === "error") return;
      fail(cause);
    },
  };
}
