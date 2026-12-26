// Keep the trigger mounted, including keyboard focus, while the sign-in watcher loads after the first frame.
import { useState } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { openAppConnections, useAppConnectionsState } from "./appConnectionsOpen.ts";
import { AppsIcon } from "./appsIcon.tsx";
import "./appConnectionsEntry.css";

export interface AppConnectionsButtonProps {
  readonly place?: "dock" | "inspector";
}

const DeferredAttention = deferredSurface(
  () => import("./AppConnectionsButtonLive.tsx").then((m) => m.AppConnectionsButtonLive),
  // The launcher works even when the optional sign-in watcher cannot load.
  { failed: () => null },
);

export function AppConnectionsButton({ place = "dock" }: AppConnectionsButtonProps) {
  const t = useWebT();
  const { open } = useAppConnectionsState();
  const [attention, setAttention] = useState(false);
  const label = attention ? t("botSidebar.appConnectionsNeedsLogin") : t("botSidebar.appConnections");
  const shortLabel = t("botSidebar.appConnectionsShort");
  const button = (
    <button
      type="button"
      className={place === "dock" ? "ac-entry ac-entry-dock" : "ac-entry ac-entry-inspector"}
      data-app-connections-open={place}
      aria-haspopup="dialog"
      aria-expanded={open}
      aria-label={label}
      onClick={() => openAppConnections()}
    >
      <AppsIcon size={place === "inspector" ? 20 : 18} />
      {place === "inspector" ? (
        <>
          <span className="ac-entry-label ac-entry-label-short">{shortLabel}</span>
          <span className="ac-entry-label ac-entry-label-full">{t("botSidebar.appConnections")}</span>
          {attention ? <span className="ac-entry-secondary">{t("botSidebar.appConnectionsNeedsLoginDetail")}</span> : null}
        </>
      ) : null}
      <DeferredAttention onChange={setAttention} />
      {attention ? <span className="ac-entry-dot" data-app-needs-login="" aria-hidden="true" /> : null}
    </button>
  );
  return <HintTooltip label={label}>{button}</HintTooltip>;
}
