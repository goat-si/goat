// C5-47 per-thread computer-use approved apps section for the Thread details popover.
// Lists apps granted Always allow in the current thread via `list_computer_use_apps`
// and revokes individual grants via `revoke_computer_use_app`, gated strictly on
// `host_status.computerUseApps`.
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { ComputerUseApp, ThreadId } from "@goat2/contracts-rs";
import { readComputerUseApps, revokeComputerUseApp } from "../../../../host/computerUseApps.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { useWebT } from "../../../../i18n/index.ts";
import type { HostClient } from "../../../../host/client.ts";
import { isComputerUseHistoryItem } from "../../components/chat/ComputerUseHistorySection.tsx";

const NO_SUBSCRIBE = () => () => {};
const RETRY_DELAYS = [2_000, 5_000, 15_000] as const;
const flights = new WeakMap<HostClient, Map<ThreadId, ReturnType<typeof readComputerUseApps>>>();

function readOnce(client: HostClient, threadId: ThreadId) {
  const byThread = flights.get(client) ?? new Map<ThreadId, ReturnType<typeof readComputerUseApps>>();
  flights.set(client, byThread);
  const existing = byThread.get(threadId);
  if (existing) return existing;
  const promise = readComputerUseApps(true, threadId, (body) => client.command(body));
  byThread.set(threadId, promise);
  void promise.then(() => byThread.delete(threadId), () => byThread.delete(threadId));
  return promise;
}

interface ScopedAppsState {
  readonly threadId: ThreadId;
  readonly status: "loading" | "ready" | "error";
  readonly apps: ReadonlyArray<ComputerUseApp>;
  readonly error: string | null;
  readonly revokingApp: string | null;
  readonly revokeError: string | null;
}

export function ComputerUseAppsSection({ threadId }: { readonly threadId: ThreadId }) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const [capability, setCapability] = useState<boolean | null>(null);
  const [state, setState] = useState<ScopedAppsState | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);

  const mountedRef = useRef(true);
  const activeThreadRef = useRef<ThreadId>(threadId);
  const capabilityRef = useRef<boolean | null>(capability);
  const loadSeqRef = useRef(0);
  const inFlightRevokeByThreadRef = useRef(new Set<string>());

  activeThreadRef.current = threadId;
  capabilityRef.current = capability;

  const canObserve = !!client && typeof client.subscribe === "function" && typeof client.getSnapshot === "function";
  const readGate = useSyncExternalStore(
    canObserve ? client.subscribe : NO_SUBSCRIBE,
    () => {
      if (!canObserve) return "read";
      const snapshot = client.getSnapshot();
      if (snapshot.outbox.some((entry) => entry.target.threadId === threadId && (entry.status === "queued" || entry.status === "sending"))) return "pending";
      const view = snapshot.state.threads[threadId];
      // A checkpoint or incomplete replay cannot prove that activity and grants are absent.
      if (view?.caughtUp && !view.hasOlder && (view.lines.length === 0 || view.lines[0]?.seq === 1) &&
          !Object.values(view.running ?? {}).some(isComputerUseHistoryItem) &&
          !view.lines.some((line) => line.type === "checkpoint" ||
            (line.type === "request.opened" && (line.computerUseApp != null || (line.item != null && isComputerUseHistoryItem(line.item)))) ||
            (line.type === "item.completed" && isComputerUseHistoryItem(line.item)))) return "inactive";
      return "read";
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

  // oxlint-disable-next-line goat/react-effect-budget -- Loads per-thread always-allowed apps from the host when capability or threadId changes.
  useEffect(() => {
    const seq = ++loadSeqRef.current;
    if (!client || capability !== true) {
      setState(null);
      return;
    }

    if (readGate === "inactive") {
      setState({ threadId, status: "ready", apps: [], error: null, revokingApp: null, revokeError: null });
      return;
    }
    if (readGate === "pending") return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    setState((prev) => prev?.threadId === threadId
      ? { ...prev, status: "loading", error: null }
      : { threadId, status: "loading", apps: [], error: null, revokingApp: null, revokeError: null });

    const attempt = (retry: number) => { void readOnce(client, threadId)
      .then((result) => {
        if (cancelled || !mountedRef.current || loadSeqRef.current !== seq || activeThreadRef.current !== threadId) {
          return;
        }
        if (result === null) {
          setState(null);
          return;
        }
        setState({
          threadId,
          status: "ready",
          apps: result.apps,
          error: null,
          revokingApp: null,
          revokeError: null,
        });
      })
      .catch(() => {
        if (cancelled || !mountedRef.current || loadSeqRef.current !== seq || activeThreadRef.current !== threadId) {
          return;
        }
        const delay = RETRY_DELAYS[retry];
        if (delay !== undefined) {
          setState((prev) => prev?.threadId === threadId ? { ...prev, status: "ready" } : prev);
          timer = setTimeout(() => attempt(retry + 1), delay);
          return;
        }
        setState((prev) => prev?.threadId === threadId
          ? { ...prev, status: "error", error: "load" }
          : prev);
      }); };
    attempt(0);

    return () => {
      cancelled = true;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [client, capability, threadId, reloadNonce, readGate]);

  // oxlint-disable-next-line goat/react-effect-budget -- A window focus is an external retry opportunity after exhaustion.
  useEffect(() => {
    if (state?.threadId !== threadId || state.status !== "error") return;
    const retry = () => setReloadNonce((n) => n + 1);
    window.addEventListener("focus", retry);
    return () => window.removeEventListener("focus", retry);
  }, [state?.threadId, state?.status, threadId]);

  if (!client || capability !== true) {
    return null;
  }

  // Synchronous cross-thread scope masking: if threadId changed before effects ran,
  // never render stale apps or error banners belonging to the previous thread.
  const activeState = state !== null && state.threadId === threadId ? state : null;

  const handleRevoke = async (app: string) => {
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
        capabilityRef.current !== true ||
        loadSeqRef.current !== startedAtSeq
      ) {
        return;
      }
      loadSeqRef.current += 1;
      setState({
        threadId: targetThreadId,
        status: "ready",
        apps: updated.apps,
        error: null,
        revokingApp: null,
        revokeError: null,
      });
    } catch (err: unknown) {
      if (
        !mountedRef.current ||
        activeThreadRef.current !== targetThreadId ||
        loadSeqRef.current !== startedAtSeq
      ) {
        return;
      }
      const message = err instanceof Error ? err.message : "Could not revoke app access.";
      setState((prev) =>
        prev !== null && prev.threadId === targetThreadId
          ? { ...prev, revokingApp: null, revokeError: message }
          : prev,
      );
    } finally {
      inFlightRevokeByThreadRef.current.delete(targetThreadId);
    }
  };

  return (
    <ThreadDetailsSection
      data-computer-use-apps-section=""
      headingId="thread-details-computer-use-apps-heading"
      title="Apps GOAT may control in this conversation"
    >
      {activeState === null || activeState.apps.length === 0 ? (
        <p className="px-2.5 py-1 text-xs text-muted-foreground">
          No apps always allowed in this conversation.
        </p>
      ) : (
        <ul className="flex flex-col gap-0.5" aria-label="Approved apps">
          {activeState.apps.map(({ app }) => {
            const isRevokingThis = activeState.revokingApp === app;
            const isBusy = activeState.revokingApp !== null;
            return (
              <li key={app} className="flex min-h-8 items-center justify-between gap-2 rounded-lg px-2.5 text-[13px] font-medium text-foreground/80">
                <span className="min-w-0 flex-1 truncate">{app}</span>
                <ThreadDetailsControl part="meta" tone="destructive" aria-label={`Revoke ${app}`} disabled={isBusy} onClick={() => { void handleRevoke(app); }}>
                  {isRevokingThis ? "Revoking…" : "Revoke"}
                </ThreadDetailsControl>
              </li>
            );
          })}
        </ul>
      )}
      {activeState?.status === "error" && (
        <div className="flex items-center justify-between gap-2 px-2.5 py-1">
          <p className="min-w-0 flex-1 text-xs text-muted-foreground">
            {t("computerUse.apps.loadError")}
          </p>
          <ThreadDetailsControl
            part="meta"
            onClick={() => {
              setReloadNonce((n) => n + 1);
            }}
          >
            {t("status.action.retry")}
          </ThreadDetailsControl>
        </div>
      )}
      {activeState !== null && activeState.revokeError !== null && (
        <p role="alert" className="px-2.5 pt-1 text-xs text-destructive">
          {activeState.revokeError}
        </p>
      )}
    </ThreadDetailsSection>
  );
}
