// GOAT 2: the "Remote viewer active" privacy indicator. While a paired phone or another machine holds live-view control
// of a browser tab on this machine, the person here sees a pill that stays until that control ends, with one-click
// Pause (the host refuses the viewer's input and new takeovers until Resume) and Cut (the host ends every remote
// control session; the viewer keeps watching). Host: `live_view_remote_guard`, pushed `live_view_remote_changed`.
import { useEffect, useState } from "react";
import type { LiveViewRemoteGuardAction, LiveViewRemoteState } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../../../../host/HostProvider.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { EyeIcon } from "../../../components/solar";
import { toastManager } from "../../../components/ui/toast.tsx";

const pillButton =
  "inline-flex h-6 cursor-pointer items-center rounded-full px-2.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-45";

export function RemoteViewerIndicator() {
  const client = useClient();
  const t = useWebT();
  const connection = useHostSelector((snapshot) => snapshot.connection);
  const [state, setState] = useState<LiveViewRemoteState | null>(null);
  const [busy, setBusy] = useState<LiveViewRemoteGuardAction | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to the host's pushed remote viewer state (an external store with no snapshot to read)
  useEffect(() => client.subscribeLiveViewRemote(setState), [client]);
  // Read the state on every (re)connect: the host pushes only changes. A host without the guard answers with an
  // error and the pill stays hidden.
  // oxlint-disable-next-line goat/react-effect-budget -- asks the host for the current remote viewer state on each (re)connect
  useEffect(() => {
    if (connection !== "open") return;
    void client.liveViewRemoteGuard("status");
  }, [client, connection]);

  if (!state || state.sessions.length === 0) return null;

  const viewers = new Set(state.sessions.map((session) => session.viewer));
  const viewerLabel =
    viewers.size > 1
      ? t("previewSessions.remoteViewer.severalViewers")
      : viewers.has("phone")
        ? t("previewSessions.remoteViewer.phone")
        : t("previewSessions.remoteViewer.machine");
  const count = state.sessions.length;
  const tabs = t(
    count === 1 ? "previewSessions.remoteViewer.tabsOne" : "previewSessions.remoteViewer.tabsOther",
    { count },
  );
  const disabled = busy !== null || connection !== "open";

  const run = (action: LiveViewRemoteGuardAction) => {
    if (disabled) return;
    setBusy(action);
    const fail = (message?: string) =>
      toastManager.add({
        type: "error",
        title: t("previewSessions.remoteViewer.failed"),
        ...(message ? { description: message } : {}),
      });
    void client
      .liveViewRemoteGuard(action)
      .then(
        (result) => {
          if (!result.ok) fail(result.error?.message);
        },
        (cause: unknown) => fail(cause instanceof Error ? cause.message : undefined),
      )
      .finally(() => setBusy(null));
  };

  return (
    <div
      role="status"
      aria-live="polite"
      data-remote-viewer-indicator=""
      data-paused={state.paused ? "" : undefined}
      className="fixed left-1/2 top-2 z-50 flex -translate-x-1/2 items-center gap-2 rounded-full border border-border bg-background py-1 pl-3 pr-1 text-xs text-foreground shadow-sm"
    >
      <EyeIcon className="size-3.5 shrink-0" aria-hidden="true" />
      <span className="font-medium">
        {state.paused ? t("previewSessions.remoteViewer.paused") : t("previewSessions.remoteViewer.active")}
      </span>
      <span className="text-muted-foreground">
        {t("previewSessions.remoteViewer.detail", { viewer: viewerLabel, tabs })}
      </span>
      <div className="flex items-center gap-1">
        <button
          type="button"
          data-remote-viewer-pause=""
          disabled={disabled}
          aria-pressed={state.paused}
          onClick={() => run(state.paused ? "resume" : "pause")}
          className={`${pillButton} text-muted-foreground hover:bg-muted/60 hover:text-foreground`}
        >
          {state.paused ? t("previewSessions.remoteViewer.resume") : t("previewSessions.remoteViewer.pause")}
        </button>
        <button
          type="button"
          data-remote-viewer-cut=""
          disabled={disabled}
          aria-label={t("previewSessions.remoteViewer.cutLabel")}
          onClick={() => run("cut")}
          className={`${pillButton} bg-foreground text-background hover:opacity-90`}
        >
          {t("previewSessions.remoteViewer.cut")}
        </button>
      </div>
    </div>
  );
}
