// C5-47 per-thread computer-use approved apps section for the Thread details popover.
// Lists apps granted Always allow in the current thread via `list_computer_use_apps`
// and revokes individual grants via `revoke_computer_use_app`, gated strictly on
// `host_status.computerUseApps`.
import { useEffect, useRef, useState } from "react";
import type { ComputerUseApp, ThreadId } from "@goat2/contracts-rs";
import { readComputerUseApps, revokeComputerUseApp } from "../../../../host/computerUseApps.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";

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

    let cancelled = false;
    setState({
      threadId,
      status: "loading",
      apps: [],
      error: null,
      revokingApp: null,
      revokeError: null,
    });

    void readComputerUseApps(true, threadId, (body) => client.command(body))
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
      .catch((err: unknown) => {
        if (cancelled || !mountedRef.current || loadSeqRef.current !== seq || activeThreadRef.current !== threadId) {
          return;
        }
        setState({
          threadId,
          status: "error",
          apps: [],
          error: err instanceof Error ? err.message : "Could not load approved apps.",
          revokingApp: null,
          revokeError: null,
        });
      });

    return () => {
      cancelled = true;
    };
  }, [client, capability, threadId, reloadNonce]);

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
      {activeState === null || activeState.status === "loading" ? (
        <div
          aria-label="Loading approved apps"
          className="mx-2.5 my-1.5 h-5 w-36 animate-pulse rounded bg-muted"
        />
      ) : activeState.status === "error" ? (
        <div className="flex items-center justify-between gap-2 px-2.5 py-1">
          <p role="alert" className="min-w-0 flex-1 text-xs text-destructive">
            {activeState.error ?? "Could not load approved apps."}
          </p>
          <ThreadDetailsControl
            part="meta"
            onClick={() => {
              setReloadNonce((n) => n + 1);
            }}
          >
            Retry
          </ThreadDetailsControl>
        </div>
      ) : activeState.apps.length === 0 ? (
        <p className="px-2.5 py-1 text-xs text-muted-foreground">
          No apps always allowed in this conversation.
        </p>
      ) : (
        <ul className="flex flex-col gap-0.5" aria-label="Approved apps">
          {activeState.apps.map(({ app }) => {
            const isRevokingThis = activeState.revokingApp === app;
            const isBusy = activeState.revokingApp !== null;
            return (
              <li
                key={app}
                className="flex min-h-8 items-center justify-between gap-2 rounded-lg px-2.5 text-[13px] font-medium text-foreground/80"
              >
                <span className="min-w-0 flex-1 truncate">{app}</span>
                <ThreadDetailsControl
                  part="meta"
                  tone="destructive"
                  aria-label={`Revoke ${app}`}
                  disabled={isBusy}
                  onClick={() => {
                    void handleRevoke(app);
                  }}
                >
                  {isRevokingThis ? "Revoking…" : "Revoke"}
                </ThreadDetailsControl>
              </li>
            );
          })}
        </ul>
      )}
      {activeState !== null && activeState.revokeError !== null && (
        <p role="alert" className="px-2.5 pt-1 text-xs text-destructive">
          {activeState.revokeError}
        </p>
      )}
    </ThreadDetailsSection>
  );
}
