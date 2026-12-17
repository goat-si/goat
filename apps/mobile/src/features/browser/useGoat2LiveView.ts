import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useMemo, useRef, useState } from "react";

import { connectionAtomRuntime } from "../../connection/runtime";
import { appAtomRegistry } from "../../state/atom-registry";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  goat2LiveViewInputCommand,
  goat2LiveViewNavigateCommand,
  goat2LiveViewReleaseControlCommand,
  goat2LiveViewTakeControlCommand,
  makeLiveViewControlAtom,
  makePreviewFramesAtom,
  type Goat2LiveViewActionResult,
  type Goat2LiveViewControlState,
  type Goat2LiveViewInputEvent,
  type Goat2PreviewFrame,
  type Goat2PreviewFrameEvent,
} from "./liveViewCommands";
import {
  clearAllUnresolvedReleases,
  clearUnresolvedRelease,
  enqueueTargetControlOp,
  formatLiveViewActionError,
  getUnresolvedReleaseError,
  hasUnresolvedReleases,
  isLiveViewSessionClosedCause,
  reconcileUnresolvedReleases,
  recordUnresolvedRelease,
  resetUnresolvedReleaseAttempts,
  scheduleUnresolvedReleaseReconcile,
  subscribeUnresolvedReleaseError,
  type PendingReleaseTarget,
} from "./liveViewControlQueue";
import { normalizeLiveViewController, type Goat2LiveViewSurface } from "./liveViewStatus";
export type { Goat2LiveViewSurface } from "./liveViewStatus";
export { mapLiveViewTouchToPoint } from "./liveViewCoords";
export {
  createGoat2PreviewFramesStream,
  executeGoat2LiveViewInput,
  executeGoat2LiveViewNavigate,
  executeGoat2LiveViewTakeControl,
  goat2LiveViewInputCommand,
  goat2LiveViewNavigateCommand,
  goat2LiveViewReleaseControlCommand,
  goat2LiveViewTakeControlCommand,
} from "./liveViewCommands";
export type {
  Goat2LiveViewActionResult,
  Goat2LiveViewControlState,
  Goat2LiveViewCursorPoint,
  Goat2LiveViewInputEvent,
  Goat2PreviewFrame,
  Goat2PreviewFrameEvent,
} from "./liveViewCommands";

interface ActiveLease {
  readonly epoch: number;
  readonly queueKey: string;
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly surface: Goat2LiveViewSurface;
  readonly tabId: string | null;
}

export interface Goat2LiveViewNavigateResult extends Goat2LiveViewActionResult {
  /** Set when the host opened the address in a new tab (the shown one was gone). */
  readonly openedTabId?: string;
}

export interface UseGoat2LiveViewResult {
  readonly frame: Goat2PreviewFrame | null;
  readonly unavailableReason: string | null;
  readonly control: Goat2LiveViewControlState | null;
  readonly busy: boolean;
  readonly errorMessage: string | null;
  readonly takeControl: () => Promise<Goat2LiveViewActionResult>;
  readonly releaseControl: () => Promise<Goat2LiveViewActionResult>;
  /**
   * Synchronously invalidates any pending takeControl acquisition and releases any active
   * lease (or late-settling grant) through the per-target FIFO queue.
   */
  readonly cancelAndReleaseControl: () => Promise<Goat2LiveViewActionResult>;
  readonly sendInput: (event: Goat2LiveViewInputEvent) => Promise<void>;
  /**
   * Opens an already normalized http(s) URL in the browser tab. The host grants this phone the
   * tab's lease on success, so it is tracked and given back like a lease from takeControl.
   */
  readonly navigate: (url: string) => Promise<Goat2LiveViewNavigateResult>;
}

export function useGoat2LiveView(params: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly surface: Goat2LiveViewSurface;
  readonly tabId: string | null;
  readonly enabled: boolean;
  /** Required positive read-scope gate; when false, no frame subscription is opened. */
  readonly canStream: boolean;
  /** Required positive operate-scope / capability gate; when false, control & input refuse locally. */
  readonly canControl: boolean;
}): UseGoat2LiveViewResult {
  const { environmentId, threadId, surface, tabId, enabled, canStream, canControl } = params;
  const streamEnabled = enabled && canStream;
  // Serialize control ops at (environmentId, threadId, surface) granularity (omitting tabId)
  // because an unscoped take/release (tabId === null before owner replay) affects concrete tabs
  // on the same thread+surface on the host.
  const queueKey = `${environmentId}\0${threadId}\0${surface}`;
  const stateKey = `${environmentId}\0${threadId}\0${surface}\0${tabId ?? ""}`;
  const targetKey = streamEnabled ? stateKey : null;
  const controlKey = enabled ? stateKey : null;

  const takeCmd = useAtomCommand(goat2LiveViewTakeControlCommand, { reportFailure: false });
  const releaseCmd = useAtomCommand(goat2LiveViewReleaseControlCommand, { reportFailure: false });
  const inputCmd = useAtomCommand(goat2LiveViewInputCommand, { reportFailure: false });
  const navigateCmd = useAtomCommand(goat2LiveViewNavigateCommand, { reportFailure: false });

  const framesAtom = useMemo(
    () =>
      streamEnabled && typeof (connectionAtomRuntime as { atom?: unknown })?.atom === "function"
        ? makePreviewFramesAtom(environmentId, threadId, surface, tabId)
        : null,
    [environmentId, threadId, surface, tabId, streamEnabled],
  );
  const controlAtom = useMemo(
    () =>
      enabled && typeof (connectionAtomRuntime as { atom?: unknown })?.atom === "function"
        ? makeLiveViewControlAtom(environmentId, threadId, surface, tabId)
        : null,
    [environmentId, threadId, surface, tabId, enabled],
  );

  const [frameState, setFrameState] = useState<{
    readonly key: string | null;
    readonly frame: Goat2PreviewFrame | null;
    readonly unavailableReason: string | null;
  }>({ key: null, frame: null, unavailableReason: null });
  const [controlState, setControlState] = useState<{
    readonly key: string | null;
    readonly control: Goat2LiveViewControlState | null;
  }>({ key: null, control: null });
  const [busyState, setBusyState] = useState<{
    readonly key: string | null;
    readonly busy: boolean;
  }>({ key: null, busy: false });
  const [errorState, setErrorState] = useState<{
    readonly key: string | null;
    readonly message: string | null;
  }>({ key: null, message: null });
  const [unresolvedErrorState, setUnresolvedErrorState] = useState<{
    readonly key: string | null;
    readonly message: string | null;
  }>({ key: null, message: null });

  const targetEpochRef = useRef(0);
  const controlEpochRef = useRef(0);
  const activeLeaseRef = useRef<ActiveLease | null>(null);
  const pendingTakeRef = useRef<{
    readonly controlEpoch: number;
    readonly cleanupPromise: Promise<Goat2LiveViewActionResult>;
  } | null>(null);
  const controlInFlightRef = useRef(false);
  const releaseCmdRef = useRef(releaseCmd);

  useEffect(() => {
    releaseCmdRef.current = releaseCmd;
  });

  useEffect(() => {
    if (!framesAtom || targetKey === null) {
      setFrameState({ key: null, frame: null, unavailableReason: null });
      return;
    }
    setFrameState({ key: targetKey, frame: null, unavailableReason: null });
    let active = true;
    const apply = (result: AsyncResult.AsyncResult<Goat2PreviewFrameEvent | null, unknown>) => {
      if (!active || !AsyncResult.isSuccess(result) || result.value === null) return;
      if (result.value.type === "frame") {
        setFrameState({ key: targetKey, frame: result.value, unavailableReason: null });
      } else {
        setFrameState({ key: targetKey, frame: null, unavailableReason: result.value.reason });
      }
    };
    apply(appAtomRegistry.get(framesAtom));
    const unsubscribe = appAtomRegistry.subscribe(framesAtom, apply);
    return () => {
      active = false;
      unsubscribe();
    };
  }, [framesAtom, targetKey]);

  useEffect(() => {
    const epoch = ++targetEpochRef.current;
    controlEpochRef.current += 1;
    controlInFlightRef.current = false;
    setControlState({ key: controlKey, control: null });
    setErrorState({ key: controlKey, message: null });
    setUnresolvedErrorState({
      key: controlKey,
      message: controlKey !== null ? getUnresolvedReleaseError(queueKey) : null,
    });
    setBusyState({ key: controlKey, busy: false });
    if (!controlAtom || controlKey === null) {
      return () => {
        targetEpochRef.current += 1;
        controlEpochRef.current += 1;
      };
    }
    let active = true;
    const unsubscribeUnresolved = subscribeUnresolvedReleaseError(queueKey, (message) => {
      if (active && targetEpochRef.current === epoch) {
        setUnresolvedErrorState({ key: controlKey, message });
        if (message === null) {
          setErrorState({ key: controlKey, message: null });
        }
      }
    });
    const apply = (result: AsyncResult.AsyncResult<Goat2LiveViewControlState | null, unknown>) => {
      if (!active || targetEpochRef.current !== epoch || !AsyncResult.isSuccess(result)) return;
      const next = result.value;
      if (next === null) {
        // Session disconnected: host dropped all leases on this connection.
        clearAllUnresolvedReleases(queueKey);
        if (activeLeaseRef.current?.epoch === epoch) {
          activeLeaseRef.current = null;
        }
      } else if (normalizeLiveViewController(next.controller) === "you") {
        activeLeaseRef.current = {
          epoch,
          queueKey,
          environmentId,
          threadId,
          surface,
          tabId: next.tabId ?? tabId,
        };
      } else {
        clearUnresolvedRelease(queueKey, next.tabId ?? tabId);
        if (activeLeaseRef.current?.epoch === epoch) {
          activeLeaseRef.current = null;
        }
      }
      setControlState({ key: controlKey, control: next });
    };
    apply(appAtomRegistry.get(controlAtom));
    const unsubscribe = appAtomRegistry.subscribe(controlAtom, apply);

    // If a prior unmount/tab-switch/stale-take left an unresolved release on this thread+surface,
    // immediately reconcile it inside the FIFO queue and restart bounded background backoff if needed.
    if (hasUnresolvedReleases(queueKey)) {
      resetUnresolvedReleaseAttempts(queueKey);
      void enqueueTargetControlOp(queueKey, async () => {
        const reconciled = await reconcileUnresolvedReleases(queueKey, releaseCmdRef.current);
        if (!reconciled.ok && hasUnresolvedReleases(queueKey)) {
          scheduleUnresolvedReleaseReconcile(queueKey, releaseCmdRef.current);
        }
      });
    }

    return () => {
      active = false;
      targetEpochRef.current += 1;
      controlEpochRef.current += 1;
      unsubscribe();
      unsubscribeUnresolved();
      const lease = activeLeaseRef.current;
      if (lease !== null && lease.epoch === epoch) {
        void enqueueTargetControlOp(lease.queueKey, async () => {
          const releaseTarget: PendingReleaseTarget = {
            environmentId: lease.environmentId,
            threadId: lease.threadId,
            surface: lease.surface,
            tabId: lease.tabId,
          };
          const releaseInput = {
            environmentId: lease.environmentId,
            input: {
              threadId: lease.threadId,
              surface: lease.surface,
              ...(lease.tabId !== null ? { tabId: lease.tabId } : {}),
            },
          };
          const first = await releaseCmdRef.current(releaseInput);
          if (first !== undefined && AsyncResult.isFailure(first)) {
            // Bounded single immediate retry inside the thread+surface FIFO slot; if it still fails,
            // record in the lifecycle-independent reconciler so passive listeners show the error AND
            // bounded exponential-backoff background retries release the lease even with zero future
            // user action or remount.
            const retry = await releaseCmdRef.current(releaseInput);
            if (retry !== undefined && AsyncResult.isFailure(retry)) {
              if (isLiveViewSessionClosedCause(retry.cause)) {
                clearAllUnresolvedReleases(lease.queueKey);
              } else {
                const errMsg = formatLiveViewActionError(retry.cause, "Could not release control.");
                recordUnresolvedRelease(lease.queueKey, releaseTarget, errMsg, releaseCmdRef.current);
              }
              return;
            }
          }
          clearUnresolvedRelease(lease.queueKey, lease.tabId);
          if (activeLeaseRef.current === lease) {
            activeLeaseRef.current = null;
          }
        });
      }
    };
  }, [controlAtom, controlKey, queueKey, environmentId, threadId, surface, tabId]);

  // If operate scope or capability is revoked mid-session (including while takeControl is pending),
  // invalidate pending acquisition synchronously and release any active lease through the FIFO queue,
  // preserving tracking in both activeLeaseRef and unresolvedReleasesByQueue if release fails.
  useEffect(() => {
    if (canControl) return;
    controlEpochRef.current += 1;
    controlInFlightRef.current = false;
    setBusyState({ key: controlKey, busy: false });
    const lease = activeLeaseRef.current;
    if (lease === null || lease.epoch !== targetEpochRef.current) return;
    void enqueueTargetControlOp(lease.queueKey, async () => {
      const result = await releaseCmdRef.current({
        environmentId: lease.environmentId,
        input: {
          threadId: lease.threadId,
          surface: lease.surface,
          ...(lease.tabId !== null ? { tabId: lease.tabId } : {}),
        },
      });
      if (result !== undefined && AsyncResult.isFailure(result)) {
        const errMsg = formatLiveViewActionError(result.cause, "Could not release control.");
        if (isLiveViewSessionClosedCause(result.cause)) {
          clearAllUnresolvedReleases(lease.queueKey);
        } else {
          recordUnresolvedRelease(
            lease.queueKey,
            {
              environmentId: lease.environmentId,
              threadId: lease.threadId,
              surface: lease.surface,
              tabId: lease.tabId,
            },
            errMsg,
            releaseCmdRef.current,
          );
        }
        if (targetEpochRef.current === lease.epoch) {
          setErrorState({
            key: controlKey,
            message: errMsg,
          });
        }
        return;
      }
      clearUnresolvedRelease(lease.queueKey, lease.tabId);
      if (activeLeaseRef.current === lease) {
        activeLeaseRef.current = null;
      }
      if (targetEpochRef.current === lease.epoch && result !== undefined && AsyncResult.isSuccess(result)) {
        setControlState({ key: controlKey, control: result.value });
      }
    });
  }, [canControl, controlKey]);

  const takeControl = (): Promise<Goat2LiveViewActionResult> => {
    if (!enabled || controlKey === null) {
      return Promise.resolve({ ok: false, errorMessage: "Live view is not active." });
    }
    if (!canControl) {
      const message = "This device cannot take control of live view.";
      setErrorState({ key: controlKey, message });
      return Promise.resolve({ ok: false, errorMessage: message });
    }
    if (controlInFlightRef.current) {
      return Promise.resolve({
        ok: false,
        errorMessage: "A control request is already in progress.",
      });
    }
    const targetEpoch = targetEpochRef.current;
    const controlEpoch = ++controlEpochRef.current;
    const target = { environmentId, threadId, surface, tabId };
    const opQueueKey = queueKey;
    controlInFlightRef.current = true;
    setBusyState({ key: controlKey, busy: true });
    setErrorState({ key: controlKey, message: null });

    let resolveCleanup!: (outcome: Goat2LiveViewActionResult) => void;
    const cleanupPromise = new Promise<Goat2LiveViewActionResult>((resolve) => {
      resolveCleanup = resolve;
    });

    const promise = enqueueTargetControlOp<Goat2LiveViewActionResult>(opQueueKey, async () => {
      // Re-check after waiting for any prior release/take on this thread+surface to finish.
      if (targetEpochRef.current !== targetEpoch || controlEpochRef.current !== controlEpoch) {
        resolveCleanup({ ok: true });
        return { ok: false };
      }
      // Reconcile any unresolved failed releases on this thread+surface BEFORE acquiring a new lease.
      // Never overwrite an unresolved lease if the host still refuses release.
      if (hasUnresolvedReleases(opQueueKey)) {
        const reconciled = await reconcileUnresolvedReleases(opQueueKey, releaseCmdRef.current);
        if (!reconciled.ok) {
          const message = reconciled.errorMessage ?? "Could not release control.";
          if (hasUnresolvedReleases(opQueueKey)) {
            resetUnresolvedReleaseAttempts(opQueueKey);
            scheduleUnresolvedReleaseReconcile(opQueueKey, releaseCmdRef.current);
          }
          if (targetEpochRef.current === targetEpoch && controlEpochRef.current === controlEpoch) {
            setErrorState({ key: controlKey, message });
          }
          resolveCleanup({ ok: false, errorMessage: message });
          return { ok: false, errorMessage: message };
        }
        if (targetEpochRef.current !== targetEpoch || controlEpochRef.current !== controlEpoch) {
          resolveCleanup({ ok: true });
          return { ok: false };
        }
      }
      const result = await takeCmd({
        environmentId: target.environmentId,
        input: {
          threadId: target.threadId,
          surface: target.surface,
          ...(target.tabId !== null ? { tabId: target.tabId } : {}),
        },
      });
      const stale =
        targetEpochRef.current !== targetEpoch || controlEpochRef.current !== controlEpoch;
      if (AsyncResult.isSuccess(result)) {
        const granted =
          result.value !== null && normalizeLiveViewController(result.value.controller) === "you";
        const resolvedTabId = result.value?.tabId ?? target.tabId;
        if (stale) {
          // Target changed, backgrounded, revoked, stopped, or unmounted while takeControl was in flight:
          // release the concrete host-resolved tabId INSIDE this thread+surface FIFO slot BEFORE any
          // subsequent takeControl on the same thread+surface can execute. On failure, persist the
          // unresolved lease in `unresolvedReleasesByQueue` so later mounts/takes reconcile it.
          if (granted) {
            const releaseRes = await releaseCmdRef.current({
              environmentId: target.environmentId,
              input: {
                threadId: target.threadId,
                surface: target.surface,
                ...(resolvedTabId !== null ? { tabId: resolvedTabId } : {}),
              },
            });
            if (releaseRes !== undefined && AsyncResult.isFailure(releaseRes)) {
              if (isLiveViewSessionClosedCause(releaseRes.cause)) {
                clearAllUnresolvedReleases(opQueueKey);
                resolveCleanup({ ok: true });
                return { ok: false };
              }
              const errMsg = formatLiveViewActionError(releaseRes.cause, "Could not release control.");
              recordUnresolvedRelease(
                opQueueKey,
                {
                  environmentId: target.environmentId,
                  threadId: target.threadId,
                  surface: target.surface,
                  tabId: resolvedTabId,
                },
                errMsg,
                releaseCmdRef.current,
              );
              resolveCleanup({ ok: false, errorMessage: errMsg });
              return { ok: false, errorMessage: errMsg };
            }
            clearUnresolvedRelease(opQueueKey, resolvedTabId);
          }
          resolveCleanup({ ok: true });
          return { ok: false };
        }
        if (granted) {
          activeLeaseRef.current = {
            epoch: targetEpoch,
            queueKey: opQueueKey,
            environmentId: target.environmentId,
            threadId: target.threadId,
            surface: target.surface,
            tabId: resolvedTabId,
          };
        } else if (activeLeaseRef.current?.epoch === targetEpoch) {
          activeLeaseRef.current = null;
        }
        if (result.value !== null) {
          setControlState({ key: controlKey, control: result.value });
        }
        resolveCleanup({ ok: true });
        return { ok: true };
      }
      if (AsyncResult.isFailure(result)) {
        const message = formatLiveViewActionError(result.cause, "Could not take control.");
        if (!stale) {
          setErrorState({ key: controlKey, message });
        }
        resolveCleanup({ ok: true });
        return { ok: false, errorMessage: message };
      }
      resolveCleanup({ ok: true });
      return { ok: false };
    })
      .catch((error: unknown) => {
        const message =
          error instanceof Error && error.message.trim().length > 0
            ? error.message.trim()
            : "Could not take control.";
        resolveCleanup({ ok: false, errorMessage: message });
        return { ok: false, errorMessage: message };
      })
      .finally(() => {
        if (pendingTakeRef.current?.controlEpoch === controlEpoch) {
          pendingTakeRef.current = null;
        }
        if (targetEpochRef.current === targetEpoch && controlEpochRef.current === controlEpoch) {
          controlInFlightRef.current = false;
          setBusyState({ key: controlKey, busy: false });
        }
      });

    pendingTakeRef.current = { controlEpoch, cleanupPromise };
    return promise;
  };

  // Opening an address needs the tab's lease (the screen offers it only while this phone is in
  // control). It runs beside the control queue, like input, so a slow page never holds up Release;
  // a reply for an earlier target is dropped. A fallback Open answers with a new tab and moves the
  // lease there, so the lease this hook gives back follows it.
  const navigate = async (url: string): Promise<Goat2LiveViewNavigateResult> => {
    if (surface !== "browser" || !enabled || !canControl || controlKey === null) {
      return { ok: false, errorMessage: "This device cannot open an address here." };
    }
    const epoch = targetEpochRef.current;
    const result = await navigateCmd({
      environmentId,
      input: { threadId, ...(tabId !== null ? { tabId } : {}), url },
    });
    if (targetEpochRef.current !== epoch) return { ok: false };
    if (AsyncResult.isFailure(result)) {
      const message = formatLiveViewActionError(result.cause, "Could not open this address.");
      setErrorState({ key: controlKey, message });
      return { ok: false, errorMessage: message };
    }
    setErrorState({ key: controlKey, message: null });
    const control = AsyncResult.isSuccess(result) ? result.value : null;
    const openedTabId = control?.tabId ?? tabId;
    const lease = activeLeaseRef.current;
    if (lease?.epoch === epoch && openedTabId !== lease.tabId) {
      activeLeaseRef.current = { ...lease, tabId: openedTabId };
    }
    if (control !== null && openedTabId === tabId) setControlState({ key: controlKey, control });
    return { ok: true, ...(openedTabId !== null && openedTabId !== tabId ? { openedTabId } : {}) };
  };

  const releaseControl = (): Promise<Goat2LiveViewActionResult> => {
    if (controlKey === null) {
      return Promise.resolve({ ok: true });
    }
    const targetEpoch = targetEpochRef.current;
    const controlEpoch = ++controlEpochRef.current;
    const target = { environmentId, threadId, surface, tabId };
    const opQueueKey = queueKey;
    controlInFlightRef.current = true;
    setBusyState({ key: controlKey, busy: true });
    setErrorState({ key: controlKey, message: null });

    return enqueueTargetControlOp<Goat2LiveViewActionResult>(opQueueKey, async () => {
      const leaseTabId =
        activeLeaseRef.current?.epoch === targetEpoch ? activeLeaseRef.current.tabId : target.tabId;
      const result = await releaseCmd({
        environmentId: target.environmentId,
        input: {
          threadId: target.threadId,
          surface: target.surface,
          ...(leaseTabId !== null ? { tabId: leaseTabId } : {}),
        },
      });
      const stale =
        targetEpochRef.current !== targetEpoch || controlEpochRef.current !== controlEpoch;
      if (AsyncResult.isSuccess(result)) {
        clearUnresolvedRelease(opQueueKey, leaseTabId);
        if (activeLeaseRef.current?.epoch === targetEpoch) {
          activeLeaseRef.current = null;
        }
        const reconciled: Goat2LiveViewActionResult = hasUnresolvedReleases(opQueueKey)
          ? await reconcileUnresolvedReleases(opQueueKey, releaseCmdRef.current)
          : { ok: true };
        if (!stale) {
          setControlState({ key: controlKey, control: result.value });
          if (!reconciled.ok && reconciled.errorMessage) {
            setErrorState({ key: controlKey, message: reconciled.errorMessage });
          }
        }
        return reconciled;
      }
      if (AsyncResult.isFailure(result)) {
        const message = formatLiveViewActionError(result.cause, "Could not release control.");
        if (isLiveViewSessionClosedCause(result.cause)) {
          clearAllUnresolvedReleases(opQueueKey);
        } else {
          recordUnresolvedRelease(
            opQueueKey,
            {
              environmentId: target.environmentId,
              threadId: target.threadId,
              surface: target.surface,
              tabId: leaseTabId,
            },
            message,
            releaseCmdRef.current,
          );
        }
        if (!stale) {
          setErrorState({ key: controlKey, message });
        }
        return { ok: false, errorMessage: message };
      }
      return { ok: false };
    }).finally(() => {
      if (targetEpochRef.current === targetEpoch && controlEpochRef.current === controlEpoch) {
        controlInFlightRef.current = false;
        setBusyState({ key: controlKey, busy: false });
      }
    });
  };

  const cancelAndReleaseControl = (): Promise<Goat2LiveViewActionResult> => {
    const pending = pendingTakeRef.current;
    const hasLease =
      activeLeaseRef.current !== null &&
      activeLeaseRef.current.epoch === targetEpochRef.current;
    // Synchronously bump controlEpoch so any pending takeControl self-releases instead of activating.
    controlEpochRef.current += 1;
    controlInFlightRef.current = false;
    setBusyState({ key: controlKey, busy: false });

    if (hasLease) {
      return releaseControl();
    }
    if (pending !== null) {
      // Wait for the invalidated in-flight takeControl (+ its stale auto-release) to settle.
      // If that cleanup succeeded and earlier unresolved leases still exist, reconcile them too.
      return pending.cleanupPromise.then((pendingOutcome) => {
        if (!pendingOutcome.ok || !hasUnresolvedReleases(queueKey)) {
          return pendingOutcome;
        }
        return enqueueTargetControlOp(queueKey, () =>
          reconcileUnresolvedReleases(queueKey, releaseCmdRef.current),
        );
      });
    }
    if (hasUnresolvedReleases(queueKey)) {
      return enqueueTargetControlOp(queueKey, () =>
        reconcileUnresolvedReleases(queueKey, releaseCmdRef.current),
      );
    }
    return Promise.resolve({ ok: true });
  };

  const sendInput = async (event: Goat2LiveViewInputEvent) => {
    if (!enabled || !canControl || controlKey === null) return;
    const epoch = targetEpochRef.current;
    const result = await inputCmd({
      environmentId,
      input: { threadId, surface, ...(tabId !== null ? { tabId } : {}), event },
    });
    if (targetEpochRef.current === epoch && AsyncResult.isFailure(result)) {
      const message = formatLiveViewActionError(result.cause, "");
      if (message.length > 0) {
        setErrorState({ key: controlKey, message });
      }
    }
  };

  // Synchronous key-gated projection prevents a 1-frame stale JPEG or control flash before effects run.
  const frame =
    targetKey !== null && frameState.key === targetKey ? frameState.frame : null;
  const unavailableReason =
    targetKey !== null && frameState.key === targetKey ? frameState.unavailableReason : null;
  const control =
    controlKey !== null && controlState.key === controlKey ? controlState.control : null;
  const busy = controlKey !== null && busyState.key === controlKey ? busyState.busy : false;
  const explicitError =
    controlKey !== null && errorState.key === controlKey ? errorState.message : null;
  const unresolvedError =
    controlKey !== null && unresolvedErrorState.key === controlKey
      ? unresolvedErrorState.message
      : null;
  const errorMessage = explicitError ?? unresolvedError;

  return {
    frame,
    unavailableReason,
    control,
    busy,
    errorMessage,
    takeControl,
    releaseControl,
    cancelAndReleaseControl,
    sendInput,
    navigate,
  };
}
