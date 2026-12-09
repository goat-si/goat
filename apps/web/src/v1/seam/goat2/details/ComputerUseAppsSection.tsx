import { useLatestRef } from "../../../../lib/useLatest";
// C5-47 per-thread computer-use approved apps section for the Thread details popover.
// Lists apps granted Always allow in the current thread via `list_computer_use_apps`
// and revokes individual grants via `revoke_computer_use_app`, gated strictly on
// `host_status.computerUseApps`.
import { useEffect, useId, useRef, useState, useSyncExternalStore, type Dispatch, type SetStateAction } from "react";
import type { ComputerUseApp, RequestOpened, ThreadId } from "@goat2/contracts-rs";
import {
  isRetryableComputerUseAppsError,
  readComputerUseApps,
  revokeComputerUseApp,
} from "../../../../host/computerUseApps.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { useWebT } from "../../../../i18n/index.ts";
import type { HostClient } from "../../../../host/client.ts";
import { isComputerUseHistoryItem } from "../../components/chat/ComputerUseHistorySection.tsx";

const NO_SUBSCRIBE = () => () => {};
const LOADING_DELAY_MS = 300;
const LOADING_MIN_HOLD_MS = 400;
const STILL_LOADING_DELAY_MS = 5_000;
const RETRY_BASE_DELAYS_MS = [500, 1_000, 2_000] as const;
const ATTEMPT_TIMEOUTS_MS = [2_500, 1_500, 1_500, 1_000] as const;
const MANUAL_RETRY_TIMEOUT_MS = 10_000;
const MAX_SILENT_RETRY_WINDOW_MS = 10_000;

interface InFlightRead {
  readonly grantKey: string;
  readonly promise: ReturnType<typeof readComputerUseApps>;
  readonly retire: () => void;
}

const flights = new WeakMap<HostClient, Map<ThreadId, InFlightRead>>();

function jitteredDelayMs(baseMs: number): number {
  const factor = 0.8 + Math.random() * 0.4;
  return Math.round(baseMs * factor);
}

function acquireFlight(
  client: HostClient,
  threadId: ThreadId,
  grantKey: string,
  forceFresh = false,
): InFlightRead {
  const byThread = flights.get(client) ?? new Map<ThreadId, InFlightRead>();
  flights.set(client, byThread);
  const existing = byThread.get(threadId);
  if (existing && (forceFresh || existing.grantKey !== grantKey)) {
    existing.retire();
  }
  const current = byThread.get(threadId);
  if (current) return current;

  let retired = false;
  let entry!: InFlightRead;

  const retire = () => {
    if (retired) return;
    retired = true;
    if (byThread.get(threadId) === entry) {
      byThread.delete(threadId);
    }
  };

  const promise = readComputerUseApps(true, threadId, (body) => client.command(body));
  void promise.then(retire, retire);

  entry = { grantKey, promise, retire };
  byThread.set(threadId, entry);
  return entry;
}

type LoadingPhase = "blank" | "loading" | "slow";

interface ScopedAppsState {
  readonly threadId: ThreadId;
  readonly status: "loading" | "ready" | "error";
  readonly phase: LoadingPhase;
  readonly apps: ReadonlyArray<ComputerUseApp> | null;
  readonly retryableError: boolean;
  readonly manualRetry: boolean;
  readonly revokingApp: string | null;
  readonly revokeError: string | null;
}

function isComputerUseAppRequest(
  request: Pick<RequestOpened, "computerUseApp" | "item">,
): boolean {
  return (
    request.computerUseApp != null ||
    (request.item != null && isComputerUseHistoryItem(request.item))
  );
}

function focusHeadingIfWithinSection(section: HTMLElement | null) {
  if (!section) return;
  const activeEl = document.activeElement;
  if (activeEl !== null && activeEl !== document.body && !section.contains(activeEl)) {
    return;
  }
  const heading = section.querySelector<HTMLElement>("h3");
  if (heading) {
    heading.tabIndex = -1;
    heading.focus({ preventScroll: true });
  }
}

interface RevokeContext {
  readonly threadId: ThreadId;
  readonly client: HostClient;
  readonly capabilityRef: { readonly current: boolean | null };
  readonly inFlightRevokeByThreadRef: { readonly current: Set<string> };
  readonly loadSeqRef: { current: number };
  readonly mountedRef: { readonly current: boolean };
  readonly activeThreadRef: { readonly current: ThreadId };
  readonly lastAppsRef: { current: { readonly threadId: ThreadId; readonly apps: ReadonlyArray<ComputerUseApp> | null } };
  readonly tRef: { readonly current: ReturnType<typeof useWebT> };
  readonly setState: Dispatch<SetStateAction<ScopedAppsState | null>>;
}

// Outside the component: React Compiler does not compile try/finally. The revoke guard clears in the same microtask as before.
async function revokeApp(
  { threadId, client, capabilityRef, inFlightRevokeByThreadRef, loadSeqRef, mountedRef, activeThreadRef, lastAppsRef, tRef, setState }: RevokeContext,
  app: string,
) {
  const targetThreadId = threadId;
  if (capabilityRef.current !== true || inFlightRevokeByThreadRef.current.has(targetThreadId)) {
    return;
  }
  const startedAtSeq = loadSeqRef.current;
  inFlightRevokeByThreadRef.current.add(targetThreadId);
  setState((prev) =>
    prev !== null && prev.threadId === targetThreadId
      ? { ...prev, revokingApp: app, revokeError: null }
      : prev,
  );
  try {
    const updated = await revokeComputerUseApp(
      true,
      targetThreadId,
      app,
      (body, id) => (id === undefined ? client.command(body) : client.command(body, id)),
    );
    if (
      !mountedRef.current ||
      activeThreadRef.current !== targetThreadId ||
      capabilityRef.current !== true
    ) {
      return;
    }
    if (loadSeqRef.current !== startedAtSeq) {
      setState((prev) =>
        prev !== null && prev.threadId === targetThreadId && prev.revokingApp === app
          ? { ...prev, revokingApp: null }
          : prev,
      );
      return;
    }
    loadSeqRef.current += 1;
    lastAppsRef.current = { threadId: targetThreadId, apps: updated.apps };
    setState({
      threadId: targetThreadId,
      status: "ready",
      phase: "blank",
      apps: updated.apps,
      retryableError: false,
      manualRetry: false,
      revokingApp: null,
      revokeError: null,
    });
  } catch (err: unknown) {
    if (!mountedRef.current || activeThreadRef.current !== targetThreadId) {
      return;
    }
    if (loadSeqRef.current !== startedAtSeq) {
      setState((prev) =>
        prev !== null && prev.threadId === targetThreadId && prev.revokingApp === app
          ? { ...prev, revokingApp: null }
          : prev,
      );
      return;
    }
    const message = err instanceof Error ? err.message : tRef.current("computerUse.apps.revokeError");
    setState((prev) =>
      prev !== null && prev.threadId === targetThreadId
        ? { ...prev, revokingApp: null, revokeError: message }
        : prev,
    );
  } finally {
    inFlightRevokeByThreadRef.current.delete(targetThreadId);
  }

}

export function ComputerUseAppsSection({ threadId }: { readonly threadId: ThreadId }) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const generatedId = useId();
  const headingId = `thread-details-computer-use-apps-heading-${generatedId}`;

  const [capability, setCapability] = useState<boolean | null>(null);
  const [state, setState] = useState<ScopedAppsState | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [announcement, setAnnouncement] = useState("");

  const mountedRef = useRef(true);
  const sectionRef = useRef<HTMLElement | null>(null);
  const activeThreadRef = useLatestRef(threadId);
  const capabilityRef = useLatestRef(capability);
  const loadSeqRef = useRef(0);
  const inFlightRevokeByThreadRef = useRef(new Set<string>());
  const lastAppsRef = useRef<{ readonly threadId: ThreadId; readonly apps: ReadonlyArray<ComputerUseApp> | null }>({
    threadId,
    apps: null,
  });
  const loadingShownAtRef = useRef<{ readonly threadId: ThreadId; readonly at: number | null }>({
    threadId,
    at: null,
  });
  const pendingManualRetryRef = useRef(false);
  const tRef = useLatestRef(t);


  const canObserve = !!client && typeof client.subscribe === "function" && typeof client.getSnapshot === "function";
  const readGate = useSyncExternalStore(
    canObserve ? client.subscribe : NO_SUBSCRIBE,
    () => {
      if (!canObserve) return "read";
      const snapshot = client.getSnapshot();
      if (snapshot.outbox.some((entry) => entry.target.threadId === threadId && (entry.status === "queued" || entry.status === "sending"))) {
        return "pending";
      }
      const view = snapshot.state.threads[threadId];
      // Wait for an active initial replay to finish before deciding whether a quiet read is needed.
      if (view && !view.caughtUp && !view.subscriptionError) {
        return "pending";
      }
      // Complete contiguous history from seq 1 with no CUA activity proves no standing grant exists.
      // Checkpoint lines emitted after normal turns do not hide earlier events when seq 1..N are present.
      const isCompleteContiguousHistory =
        view != null &&
        !view.hasOlder &&
        view.lines.every((line, index) => line.seq === index + 1);
      if (
        view?.caughtUp &&
        isCompleteContiguousHistory &&
        !Object.values(view.running ?? {}).some(isComputerUseHistoryItem) &&
        !view.lines.some((line) =>
          (line.type === "request.opened" && isComputerUseAppRequest(line)) ||
          (line.type === "item.completed" && isComputerUseHistoryItem(line.item)),
        )
      ) {
        return "inactive";
      }
      // Track the latest standing-grant resolution (Always allow / Revoke) so an open details panel
      // refreshes automatically when a person grants or revokes an app in this conversation.
      // Match known request IDs from checkpoint openRequests and request.opened lines; only fall
      // back on partial history when the matching open record is missing.
      let grantSeq = 0;
      if (view) {
        const partialHistory = !isCompleteContiguousHistory;
        const knownRequestIsCua = new Map<string, boolean>();
        const recordOpenRequest = (
          request: Pick<RequestOpened, "requestId" | "computerUseApp" | "item">,
        ) => {
          const isCua = isComputerUseAppRequest(request);
          knownRequestIsCua.set(
            request.requestId,
            isCua || (knownRequestIsCua.get(request.requestId) ?? false),
          );
        };
        for (const open of view.checkpointFold?.openRequests ?? []) {
          recordOpenRequest(open);
        }
        for (const line of view.lines) {
          if (line.type === "checkpoint") {
            for (const open of line.fold?.openRequests ?? []) {
              recordOpenRequest(open);
            }
          } else if (line.type === "request.opened") {
            recordOpenRequest(line);
          } else if (
            line.type === "request.resolved" &&
            (line.outcome === "acceptForSession" || line.outcome === "acceptAlways" || line.outcome === "withdrawn")
          ) {
            const knownIsCua = knownRequestIsCua.get(line.requestId);
            if (knownIsCua === true || (knownIsCua === undefined && partialHistory)) {
              if (line.seq > grantSeq) grantSeq = line.seq;
            }
          }
        }
      }
      return grantSeq > 0 ? `read:${grantSeq}` : "read";
    },
  );

  // oxlint-disable-next-line goat/react-effect-budget -- Tracks unmount so late async command replies never write state after teardown.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to the external HostClient capability feed for host_status.computerUseApps.
  useEffect(() => {
    if (!client) {
      setCapability(null);
      return;
    }
    return client.watchComputerUseAppsCapability(setCapability);
  }, [client]);

  // oxlint-disable-next-line goat/react-effect-budget -- Loads per-thread always-allowed apps from the host when capability, threadId, or retry state changes.
  useEffect(() => {
    const seq = ++loadSeqRef.current;

    if (!client || capability !== true) {
      pendingManualRetryRef.current = false;
      lastAppsRef.current = { threadId, apps: null };
      loadingShownAtRef.current = { threadId, at: null };
      setState(null);
      setAnnouncement("");
      return;
    }

    if (lastAppsRef.current.threadId !== threadId) {
      pendingManualRetryRef.current = false;
      lastAppsRef.current = { threadId, apps: null };
      loadingShownAtRef.current = { threadId, at: null };
      setAnnouncement("");
    }
    if (loadingShownAtRef.current.threadId !== threadId) {
      loadingShownAtRef.current = { threadId, at: null };
    }

    const cached = lastAppsRef.current.threadId === threadId ? lastAppsRef.current.apps : null;
    const hasCachedApps = cached !== null && cached.length > 0;
    const markLoadingShown = () => {
      if (loadingShownAtRef.current.threadId !== threadId || loadingShownAtRef.current.at === null) {
        loadingShownAtRef.current = { threadId, at: Date.now() };
      }
    };
    const clearLoadingShown = () => {
      loadingShownAtRef.current = { threadId, at: null };
    };
    const loadingShownAt = () =>
      loadingShownAtRef.current.threadId === threadId ? loadingShownAtRef.current.at : null;

    if (readGate === "pending") {
      // Keep pendingManualRetryRef armed until readGate clears, and advance loading timers so a slow replay never stalls blank.
      const manualPending = pendingManualRetryRef.current;
      let pendingCancelled = false;
      let pendingLoadingTimer: ReturnType<typeof setTimeout> | undefined;
      let pendingSlowTimer: ReturnType<typeof setTimeout> | undefined;

      setState((prev) => {
        if (prev?.threadId === threadId) {
          return manualPending ? { ...prev, status: "loading", manualRetry: true } : prev;
        }
        return {
          threadId,
          status: "loading",
          phase: "blank",
          apps: hasCachedApps ? cached : null,
          retryableError: false,
          manualRetry: manualPending,
          revokingApp: null,
          revokeError: null,
        };
      });

      if (!manualPending && !hasCachedApps) {
        pendingLoadingTimer = setTimeout(() => {
          pendingLoadingTimer = undefined;
          if (pendingCancelled || !mountedRef.current || loadSeqRef.current !== seq || activeThreadRef.current !== threadId) return;
          markLoadingShown();
          setState((prev) =>
            prev?.threadId === threadId && prev.status === "loading" && prev.phase === "blank"
              ? { ...prev, phase: "loading" }
              : prev,
          );
        }, LOADING_DELAY_MS);
        pendingSlowTimer = setTimeout(() => {
          pendingSlowTimer = undefined;
          if (pendingCancelled || !mountedRef.current || loadSeqRef.current !== seq || activeThreadRef.current !== threadId) return;
          markLoadingShown();
          setState((prev) =>
            prev?.threadId === threadId && prev.status === "loading"
              ? { ...prev, phase: "slow" }
              : prev,
          );
        }, STILL_LOADING_DELAY_MS);
      }

      return () => {
        pendingCancelled = true;
        if (pendingLoadingTimer !== undefined) clearTimeout(pendingLoadingTimer);
        if (pendingSlowTimer !== undefined) clearTimeout(pendingSlowTimer);
      };
    }

    const manual = pendingManualRetryRef.current;
    pendingManualRetryRef.current = false;

    if (readGate === "inactive") {
      // Do not populate lastAppsRef from an un-queried inactive history: if CUA starts later and the first read fails,
      // the section must show initial load error rather than pretending a previous list was loaded from the host.
      let inactiveCancelled = false;
      let inactiveHoldTimer: ReturnType<typeof setTimeout> | undefined;

      const applyInactive = () => {
        clearLoadingShown();
        setState({
          threadId,
          status: "ready",
          phase: "blank",
          apps: [],
          retryableError: false,
          manualRetry: false,
          revokingApp: null,
          revokeError: null,
        });
        if (manual) {
          setAnnouncement(tRef.current("computerUse.apps.empty"));
          focusHeadingIfWithinSection(sectionRef.current);
        }
      };

      const shownAt = loadingShownAt();
      if (shownAt !== null) {
        const remaining = LOADING_MIN_HOLD_MS - (Date.now() - shownAt);
        if (remaining > 0) {
          inactiveHoldTimer = setTimeout(() => {
            inactiveHoldTimer = undefined;
            if (!inactiveCancelled && mountedRef.current && loadSeqRef.current === seq && activeThreadRef.current === threadId) {
              applyInactive();
            }
          }, remaining);
          return () => {
            inactiveCancelled = true;
            if (inactiveHoldTimer !== undefined) clearTimeout(inactiveHoldTimer);
          };
        }
      }

      applyInactive();
      return;
    }

    const startedAt = Date.now();
    const carriedShownAt = loadingShownAt();
    let cancelled = false;
    let settled = false;
    let retriesExhausted = false;
    let outstandingFlights = 0;
    let loadingTimer: ReturnType<typeof setTimeout> | undefined;
    let slowTimer: ReturnType<typeof setTimeout> | undefined;
    let attemptTimer: ReturnType<typeof setTimeout> | undefined;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let maxWindowTimer: ReturnType<typeof setTimeout> | undefined;
    let holdTimer: ReturnType<typeof setTimeout> | undefined;

    const isStale = () =>
      cancelled || !mountedRef.current || loadSeqRef.current !== seq || activeThreadRef.current !== threadId;

    const clearAllTimers = () => {
      if (loadingTimer !== undefined) { clearTimeout(loadingTimer); loadingTimer = undefined; }
      if (slowTimer !== undefined) { clearTimeout(slowTimer); slowTimer = undefined; }
      if (attemptTimer !== undefined) { clearTimeout(attemptTimer); attemptTimer = undefined; }
      if (retryTimer !== undefined) { clearTimeout(retryTimer); retryTimer = undefined; }
      if (maxWindowTimer !== undefined) { clearTimeout(maxWindowTimer); maxWindowTimer = undefined; }
    };

    const commit = (apply: () => void) => {
      if (settled) return;
      settled = true;
      clearAllTimers();
      const shownAt = loadingShownAt();
      if (shownAt !== null) {
        const remaining = LOADING_MIN_HOLD_MS - (Date.now() - shownAt);
        if (remaining > 0) {
          holdTimer = setTimeout(() => {
            holdTimer = undefined;
            if (!isStale()) {
              clearLoadingShown();
              apply();
            }
          }, remaining);
          return;
        }
      }
      clearLoadingShown();
      apply();
    };

    const commitError = (retryable: boolean) => {
      commit(() => {
        setState((prev) =>
          prev?.threadId === threadId
            ? { ...prev, status: "error", phase: "blank", apps: hasCachedApps ? cached : null, retryableError: retryable, manualRetry: false }
            : {
                threadId,
                status: "error",
                phase: "blank",
                apps: hasCachedApps ? cached : null,
                retryableError: retryable,
                manualRetry: false,
                revokingApp: null,
                revokeError: null,
              },
        );
        setAnnouncement(
          hasCachedApps
            ? tRef.current("computerUse.apps.refreshError")
            : tRef.current("computerUse.apps.loadError"),
        );
      });
    };

    setState((prev) => {
      const preservePhase =
        !manual && !hasCachedApps && carriedShownAt !== null && prev?.threadId === threadId && prev.status === "loading"
          ? prev.phase
          : "blank";
      return {
        threadId,
        status: "loading",
        phase: preservePhase,
        apps: hasCachedApps ? cached : null,
        retryableError: false,
        manualRetry: manual,
        revokingApp: prev?.threadId === threadId ? prev.revokingApp : null,
        revokeError: prev?.threadId === threadId ? prev.revokeError : null,
      };
    });

    if (!manual) {
      if (!hasCachedApps) {
        if (carriedShownAt === null) {
          loadingTimer = setTimeout(() => {
            loadingTimer = undefined;
            if (isStale() || settled) return;
            markLoadingShown();
            setState((prev) =>
              prev?.threadId === threadId && prev.status === "loading" && prev.phase === "blank"
                ? { ...prev, phase: "loading" }
                : prev,
            );
          }, LOADING_DELAY_MS);
        }

        const slowRemaining =
          carriedShownAt !== null
            ? Math.max(0, STILL_LOADING_DELAY_MS - (Date.now() - carriedShownAt + LOADING_DELAY_MS))
            : STILL_LOADING_DELAY_MS;
        slowTimer = setTimeout(() => {
          slowTimer = undefined;
          if (isStale() || settled) return;
          markLoadingShown();
          setState((prev) =>
            prev?.threadId === threadId && prev.status === "loading"
              ? { ...prev, phase: "slow" }
              : prev,
          );
        }, slowRemaining);
      }

      maxWindowTimer = setTimeout(() => {
        maxWindowTimer = undefined;
        if (isStale() || settled) return;
        flights.get(client)?.get(threadId)?.retire();
        commitError(true);
      }, MAX_SILENT_RETRY_WINDOW_MS);
    }

    const scheduleNextRetryOrFail = (retry: number, retryable: boolean) => {
      const baseDelay = !manual && retryable ? RETRY_BASE_DELAYS_MS[retry] : undefined;
      if (baseDelay !== undefined) {
        const delay = jitteredDelayMs(baseDelay);
        const elapsed = Date.now() - startedAt;
        if (elapsed + delay < MAX_SILENT_RETRY_WINDOW_MS) {
          retryTimer = setTimeout(() => {
            retryTimer = undefined;
            if (!isStale() && !settled) attempt(retry + 1);
          }, delay);
          return;
        }
      }
      retriesExhausted = true;
      // Keep accepting replies from still-outstanding flights until all reject or the 10-second deadline expires.
      if (!manual && retryable && outstandingFlights > 0) {
        return;
      }
      commitError(retryable);
    };

    const attempt = (retry: number) => {
      const remainingBudget = MAX_SILENT_RETRY_WINDOW_MS - (Date.now() - startedAt);
      const attemptTimeout = manual
        ? MANUAL_RETRY_TIMEOUT_MS
        : Math.max(1, Math.min(ATTEMPT_TIMEOUTS_MS[retry] ?? 1_000, remainingBudget));

      const flight = acquireFlight(client, threadId, readGate, manual);
      outstandingFlights += 1;
      let attemptTimedOut = false;

      if (attemptTimer !== undefined) clearTimeout(attemptTimer);
      attemptTimer = setTimeout(() => {
        attemptTimer = undefined;
        if (isStale() || settled) return;
        attemptTimedOut = true;
        // Retire only this expired flight so a subsequent retry or manual Retry can issue a fresh read,
        // while still accepting this flight's valid reply if it resolves within the overall load window.
        flight.retire();
        scheduleNextRetryOrFail(retry, true);
      }, attemptTimeout);

      void flight.promise
        .then((result) => {
          outstandingFlights -= 1;
          if (!attemptTimedOut && attemptTimer !== undefined) {
            clearTimeout(attemptTimer);
            attemptTimer = undefined;
          }
          if (isStale() || settled) return;
          if (result === null) {
            commit(() => {
              lastAppsRef.current = { threadId, apps: null };
              setState(null);
            });
            return;
          }
          commit(() => {
            lastAppsRef.current = { threadId, apps: result.apps };
            setState({
              threadId,
              status: "ready",
              phase: "blank",
              apps: result.apps,
              retryableError: false,
              manualRetry: false,
              revokingApp: null,
              revokeError: null,
            });
            if (manual) {
              setAnnouncement(
                result.apps.length === 0
                  ? tRef.current("computerUse.apps.empty")
                  : tRef.current("computerUse.apps.retryLoaded"),
              );
              focusHeadingIfWithinSection(sectionRef.current);
            }
          });
        })
        .catch((err: unknown) => {
          outstandingFlights -= 1;
          if (!attemptTimedOut && attemptTimer !== undefined) {
            clearTimeout(attemptTimer);
            attemptTimer = undefined;
          }
          if (isStale() || settled) return;
          const retryable = isRetryableComputerUseAppsError(err);
          if (!retryable) {
            // Even a late permanent 4xx/permission denial from an earlier flight aborts retries immediately.
            commitError(false);
            return;
          }
          if (attemptTimedOut) {
            if (retriesExhausted && retryTimer === undefined && outstandingFlights === 0) {
              commitError(true);
            }
            return;
          }
          scheduleNextRetryOrFail(retry, true);
        });
    };

    attempt(0);

    return () => {
      cancelled = true;
      clearAllTimers();
      if (holdTimer !== undefined) clearTimeout(holdTimer);
    };
  }, [client, capability, threadId, reloadNonce, readGate]);

  // oxlint-disable-next-line goat/react-effect-budget -- A window focus is an external retry opportunity after retryable exhaustion.
  useEffect(() => {
    if (
      state?.threadId !== threadId ||
      state.status !== "error" ||
      !state.retryableError ||
      state.revokingApp !== null
    ) {
      return;
    }
    const retry = () => setReloadNonce((n) => n + 1);
    window.addEventListener("focus", retry);
    return () => window.removeEventListener("focus", retry);
  }, [state?.threadId, state?.status, state?.retryableError, state?.revokingApp, threadId]);

  if (!client || capability !== true) {
    return null;
  }

  // Synchronous cross-thread scope masking: if threadId changed before effects ran,
  // never render stale apps or error banners belonging to the previous thread.
  const activeState = state !== null && state.threadId === threadId ? state : null;
  const isManualRetrying = activeState?.status === "loading" && activeState.manualRetry;

  const handleManualRetry = () => {
    if (isManualRetrying || activeState?.revokingApp !== null) return;
    // Clear announcement synchronously so a fast/microtask repeat failure still mutates the live region.
    setAnnouncement("");
    pendingManualRetryRef.current = true;
    setReloadNonce((n) => n + 1);
  };

  const handleRevoke = (app: string) =>
    revokeApp({ threadId, client, capabilityRef, inFlightRevokeByThreadRef, loadSeqRef, mountedRef, activeThreadRef, lastAppsRef, tRef, setState }, app);

  const cachedApps = activeState?.apps ?? null;
  const hasCachedApps = cachedApps !== null && cachedApps.length > 0;
  const showErrorRow =
    activeState !== null &&
    (activeState.status === "error" || (activeState.status === "loading" && activeState.manualRetry));
  const isInitialInactive = activeState === null && readGate === "inactive";
  const showInitialLoading =
    !isInitialInactive &&
    (activeState === null ||
      (activeState.status === "loading" && !activeState.manualRetry && !hasCachedApps));
  const showConfirmedEmpty =
    isInitialInactive ||
    (activeState !== null &&
      activeState.status === "ready" &&
      cachedApps !== null &&
      cachedApps.length === 0);

  // Hide the section when confirmed empty so empty computer-use grants do not consume Details space;
  // keep it mounted while loading, on error, and when apps exist.
  if (showConfirmedEmpty && !showErrorRow && !hasCachedApps && (activeState?.revokeError ?? null) === null) {
    return announcement.length > 0 ? (
      <span role="status" aria-live="polite" aria-atomic="true" className="sr-only">
        {announcement}
      </span>
    ) : null;
  }

  const retryLabel = t("status.action.retry");
  const retryingLabel = t("computerUse.apps.retrying");

  return (
    <ThreadDetailsSection
      ref={(element) => {
        sectionRef.current = element;
        const heading = element?.querySelector<HTMLElement>("h3");
        if (heading && heading.tabIndex !== -1) heading.tabIndex = -1;
      }}
      data-computer-use-apps-section=""
      headingId={headingId}
      title={t("computerUse.apps.heading")}
    >
      {showInitialLoading ? (
        activeState?.phase === "slow" ? (
          <p className="flex min-h-8 items-center px-2.5 text-xs text-muted-foreground" aria-busy="true">
            {t("computerUse.apps.stillLoading")}
          </p>
        ) : activeState?.phase === "loading" ? (
          <p className="flex min-h-8 items-center px-2.5 text-xs text-muted-foreground" aria-busy="true">
            {t("computerUse.apps.loading")}
          </p>
        ) : (
          <div className="h-8 min-h-8 px-2.5" aria-busy="true" data-computer-use-apps-loading-spacer="" />
        )
      ) : hasCachedApps ? (
        <ul className="flex flex-col gap-0.5" aria-label={t("computerUse.apps.listAria")}>
          {cachedApps.map(({ app }) => {
            const isRevokingThis = activeState?.revokingApp === app;
            const isBusy = activeState?.revokingApp !== null || isManualRetrying;
            return (
              <li key={app} className="flex min-h-8 items-center justify-between gap-2 rounded-lg px-2.5 text-[13px] font-medium text-foreground/80">
                <span className="min-w-0 flex-1 truncate">{app}</span>
                <ThreadDetailsControl
                  part="meta"
                  tone="destructive"
                  aria-label={t("computerUse.apps.revokeAria", { app })}
                  disabled={isBusy}
                  onClick={() => { void handleRevoke(app); }}
                >
                  {isRevokingThis ? t("computerUse.apps.revoking") : t("computerUse.apps.revoke")}
                </ThreadDetailsControl>
              </li>
            );
          })}
        </ul>
      ) : showConfirmedEmpty ? (
        <div className="space-y-0.5 px-2.5 py-1">
          <p className="text-xs text-muted-foreground">{t("computerUse.apps.empty")}</p>
          <p className="text-2xs text-muted-foreground/80">{t("computerUse.apps.emptyHint")}</p>
        </div>
      ) : null}

      {showErrorRow ? (
        <div className="flex min-h-8 items-center justify-between gap-2 px-2.5 py-1">
          <p className="min-w-0 flex-1 text-xs text-muted-foreground">
            {hasCachedApps ? t("computerUse.apps.refreshError") : t("computerUse.apps.loadError")}
          </p>
          <ThreadDetailsControl
            part="meta"
            className="min-h-6 shrink-0"
            aria-disabled={isManualRetrying ? "true" : undefined}
            onClick={handleManualRetry}
          >
            <span className="inline-grid items-center justify-items-center">
              <span aria-hidden="true" className="invisible col-start-1 row-start-1">
                {retryingLabel}
              </span>
              <span aria-hidden="true" className="invisible col-start-1 row-start-1">
                {retryLabel}
              </span>
              <span data-retry-label="" className="col-start-1 row-start-1">
                {isManualRetrying ? retryingLabel : retryLabel}
              </span>
            </span>
          </ThreadDetailsControl>
        </div>
      ) : null}

      {activeState !== null && activeState.revokeError !== null ? (
        <p role="alert" className="px-2.5 pt-1 text-xs text-destructive">
          {activeState.revokeError}
        </p>
      ) : null}

      <span role="status" aria-live="polite" aria-atomic="true" className="sr-only">
        {announcement}
      </span>
    </ThreadDetailsSection>
  );
}
