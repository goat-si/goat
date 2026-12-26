// Live App Connections entry button loaded after first frame via deferredSurface: subscribes to connector
// and OAuth state to surface the needs-sign-in dot without bloating the first-frame bots entry bundle.
import { HintTooltip } from "../HintTooltip.tsx";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { appEntries, needsLoginAgain } from "./appConnectionsModel.ts";
import { openAppConnections, useAppConnectionsState } from "./appConnectionsOpen.ts";
import { useAppConnectionsData } from "./appConnectionsStore.ts";
import { AppsIcon } from "./appsIcon.tsx";

export function AppConnectionsButtonLive({ place }: { readonly place: "header" | "dock" }) {
  const t = useWebT();
  const live = useHostSelector((s) => s.connection === "open", Object.is);
  const { open, flows } = useAppConnectionsState();
  const { connectors, oauth } = useAppConnectionsData(live);
  const attention = needsLoginAgain(appEntries(connectors.data, oauth.connections, flows));
  const label = attention ? t("botSidebar.appConnectionsNeedsLogin") : t("botSidebar.appConnections");
  const button = (
    <button type="button" className={place === "header" ? "bh-icon-btn ac-entry" : "ac-entry ac-entry-dock"} data-app-connections-open={place}
      aria-haspopup="dialog" aria-expanded={open} aria-label={label} onClick={() => openAppConnections()}>
      <AppsIcon size={place === "header" ? 16 : 18} />
      {attention ? <span className="ac-entry-dot" data-app-needs-login="" aria-hidden="true" /> : null}
    </button>
  );
  return <HintTooltip label={label}>{button}</HintTooltip>;
}
