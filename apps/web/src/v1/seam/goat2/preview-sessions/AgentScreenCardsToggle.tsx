// Adapted from GOAT 1 AgentScreenCardsToggle.tsx @916b5ccc1b2; GOAT 2 session adapter.
import { ListIcon, SquareIcon } from "../../../components/solar/index.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";
import { isPreviewStackShown, usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { useDeviceState } from "../../state/device.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

export function AgentScreenCardsToggle({ threadId }: { readonly threadId: string }) {
  const t = useWebT();
  const { cards, desktopActive, stopped, client } = useComputerUseSessions();
  const { state: devices } = useDeviceState(GOAT2_ENVIRONMENT_ID);
  const shown = usePreviewSessionStack((s) => isPreviewStackShown(s, threadId));
  const hidden = usePreviewSessionStack((s) => s.hidden[threadId] ?? EMPTY);
  const setShown = usePreviewSessionStack((s) => s.setShown);
  const own = cards.filter((card) => card.threadId === threadId);
  const deviceSessions = devices.hostStatus === "disabled" ? [] : devices.sessions.filter((session) => session.threadId === threadId);
  const hasDevice = deviceSessions.length > 0;
  const hasDesktopActive =
    !stopped &&
    ((desktopActive ?? cards.some((card) => card.kind === "desktop" && card.status !== "stopped")) ||
      cards.some((card) => card.kind === "desktop" && card.keepLive === true && !!card.runId));
  const activeBrowserThreadIds = [
    ...new Set(
      cards
        .filter(
          (card): card is typeof card & { readonly threadId: string } =>
            card.kind === "browser" &&
            (card.status !== "stopped" || (card.keepLive === true && !!card.runId)) &&
            typeof card.threadId === "string" &&
            card.threadId.length > 0,
        )
        .map((card) => card.threadId),
    ),
  ];
  const hasActiveBrowser = activeBrowserThreadIds.length > 0;
  const canStop = hasDesktopActive || hasActiveBrowser;
  const stopLabel = hasActiveBrowser
    ? t("previewSessions.stopAllSessions")
    : t("previewSessions.stopAll");
  const stopHint = hasActiveBrowser
    ? t("previewSessions.stopAllSessionsHint")
    : t("previewSessions.stopAllHint");
  const handleStopAll = () => {
    if (hasDesktopActive && client) {
      void Promise.resolve(client.stopComputerUse("Stopped by user")).catch(() => {});
    }
    if (hasActiveBrowser && client && typeof client.command === "function") {
      for (const activeThreadId of activeBrowserThreadIds) {
        void Promise.resolve(client.command({ type: "stop_thread", threadId: activeThreadId })).catch(() => {});
      }
    }
  };
  const pressed = shown && !own.some((card) => hidden.includes(card.id)) && !deviceSessions.some((session) =>
    hidden.includes(JSON.stringify([session.threadId, "device", session.hostId, session.deviceId])),
  );
  if (!own.length && !hasDevice && !canStop) return null;
  return <span className="flex shrink-0 items-center gap-1" data-agent-screen-controls="">
    {canStop && <button type="button" data-agent-screen-stop-all="" className="flex size-7 items-center justify-center rounded-lg text-destructive hover:bg-accent" aria-label={stopLabel} title={stopHint} onClick={handleStopAll}><SquareIcon className="size-3.5 fill-current" /></button>}
    {(own.length > 0 || hasDevice) && <button type="button" data-agent-screen-toggle="" className="flex size-7 items-center justify-center rounded-lg hover:bg-accent" aria-label={t("previewSessions.title")} aria-pressed={pressed} title={t(pressed ? "previewSessions.hide" : "previewSessions.show")} onClick={() => setShown(threadId, !pressed)}><ListIcon className="size-4" /></button>}
  </span>;
}
const EMPTY: readonly string[] = [];
