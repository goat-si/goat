// The two ways into App Connections from Bot Home: the icon beside New bot and the button in the bottom dock.
// Renders immediately on the first frame with zero connector/OAuth/dialog imports, then upgrades via deferredSurface
// to show the needs-sign-in mark once the deferred watcher loads.
import { deferredSurface } from "../deferredSurface.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { openAppConnections, useAppConnectionsState } from "./appConnectionsOpen.ts";
import { AppsIcon } from "./appsIcon.tsx";
import "./appConnectionsEntry.css";

interface AppConnectionsButtonProps {
  readonly place: "header" | "dock";
}

function StaticAppConnectionsButton({ place }: AppConnectionsButtonProps) {
  const t = useWebT();
  const { open } = useAppConnectionsState();
  const label = t("botSidebar.appConnections");
  const button = (
    <button type="button" className={place === "header" ? "bh-icon-btn ac-entry" : "ac-entry ac-entry-dock"} data-app-connections-open={place}
      aria-haspopup="dialog" aria-expanded={open} aria-label={label} onClick={() => openAppConnections()}>
      <AppsIcon size={place === "header" ? 16 : 18} />
    </button>
  );
  return <HintTooltip label={label}>{button}</HintTooltip>;
}

const DeferredAppConnectionsButton = deferredSurface<AppConnectionsButtonProps>(
  () => import("./AppConnectionsButtonLive.tsx").then((m) => m.AppConnectionsButtonLive),
  { pending: StaticAppConnectionsButton, failed: StaticAppConnectionsButton },
);

export function AppConnectionsButton(props: AppConnectionsButtonProps) {
  return <DeferredAppConnectionsButton {...props} />;
}
