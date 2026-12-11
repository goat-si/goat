// Seam (P3-B slice 1): replaces v1 apps/web/src/browser/browserViewportActions.ts @916b5ccc1b2 (124 lines).
// v1 commits a tab's device viewport (responsive / device size) to its preview server (previewEnvironment.resize) and
// applies the returned snapshot; the per-tab queue and commit timeout keep later resizes from being overtaken. The queue,
// timeout, names and values are v1's (:10-50, :60-75, :100-124); GOAT 2 has no preview server, so the commit writes the
// viewport into the local tab registry (seam/previewStateStore.ts, this app session), which is where the host reads it
// back as v1 reads snapshot.viewport. Slice 1 shows no ⋯ menu, so no viewport other than fill is started from the UI yet.
// docs/PROVENANCE.md bridge table.
import type { PreviewViewportSetting, ScopedThreadRef } from "@goat2/contracts";

import { setGoat2BrowserTabViewport } from "../previewStateStore";

/** One browser tab as both the server (thread + tab id) and this window's runtime know it. */
export interface BrowserViewportTarget {
  readonly threadRef: ScopedThreadRef;
  readonly tabId: string;
  readonly runtimeTabId: string;
}

export const BROWSER_VIEWPORT_COMMIT_TIMEOUT_MS = 15_000;

class BrowserViewportCommitTimeoutError extends Error {
  readonly tabId: string;
  override readonly name = "BrowserViewportCommitTimeoutError";

  constructor(tabId: string) {
    super(`Timed out committing the browser viewport for tab ${tabId}`);
    this.tabId = tabId;
  }
}

const commitTails = new Map<string, Promise<void>>();

const queueBrowserViewportMutation = <A>(
  tabId: string,
  start: () => Promise<A>,
): {
  readonly started: Promise<{ readonly operation: Promise<A> }>;
  readonly execution: Promise<A>;
} => {
  const previous = commitTails.get(tabId) ?? Promise.resolve();
  const started = previous
    .catch(() => undefined)
    .then(() => ({
      operation: Promise.resolve().then(start),
    }));
  const execution = started.then(({ operation }) => operation);
  const tail = execution.then(() => undefined);
  commitTails.set(tabId, tail);
  const clear = () => {
    if (commitTails.get(tabId) === tail) commitTails.delete(tabId);
  };
  void tail.then(clear, clear);
  return { started, execution };
};

/** Serializes UI and automation mutations per tab so rollback cannot overtake a newer resize. */
export function runBrowserViewportMutation<A>(
  tabId: string,
  mutation: () => Promise<A>,
): Promise<A> {
  return queueBrowserViewportMutation(tabId, mutation).execution;
}

const runHandlerWithTimeout = (tabId: string, operation: Promise<void>): Promise<void> => {
  let timeoutId: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_resolve, reject) => {
    timeoutId = setTimeout(
      () => reject(new BrowserViewportCommitTimeoutError(tabId)),
      BROWSER_VIEWPORT_COMMIT_TIMEOUT_MS,
    );
  });
  return Promise.race([operation, timeout]).finally(() => {
    if (timeoutId !== undefined) clearTimeout(timeoutId);
  });
};

async function resizeBrowserViewport(
  target: BrowserViewportTarget,
  viewport: PreviewViewportSetting,
): Promise<void> {
  setGoat2BrowserTabViewport(target.threadRef, target.tabId, viewport);
}

/**
 * Runs `operation` after every earlier commit for the runtime tab. The
 * caller-facing timeout starts only once it reaches the front of the queue,
 * while the queue itself waits for the real operation.
 */
function queueBrowserViewportCommit(
  runtimeTabId: string,
  operation: () => Promise<void>,
): Promise<void> {
  const { started } = queueBrowserViewportMutation(runtimeTabId, operation);
  return started.then(({ operation: running }) => runHandlerWithTimeout(runtimeTabId, running));
}

export function commitBrowserViewportChange(
  target: BrowserViewportTarget,
  setting: PreviewViewportSetting,
): Promise<void> {
  return queueBrowserViewportCommit(target.runtimeTabId, () =>
    resizeBrowserViewport(target, setting),
  );
}
