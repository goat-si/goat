// In the welcome of a computer that joined others: the Hub, with the bots, can move here if this one replaces its computer.
import { useSyncExternalStore } from "react";
import { useDeviceReplacement } from "../auth/deviceReplacementStore.ts";
import { hubToTakeOver, takeOverHub } from "../auth/hubTakeover.ts";
import { ReplaceProgressCard } from "../auth/ReplaceProgressCard.tsx";
import { readFleetSnapshot, watchFleetSnapshot } from "../fleet/fleetSnapshot.ts";
import type { HostClient } from "../host/client.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT } from "../i18n/index.ts";
import { secondaryButtonStyle } from "./onboardingStyles.ts";

export function WelcomeHubOffer({ client }: { readonly client: HostClient }) {
  const t = useWebT();
  const replacement = useDeviceReplacement();
  const fleet = useSyncExternalStore(watchFleetSnapshot(client), () => readFleetSnapshot(client), () => null);
  const hub = hubToTakeOver(fleet, replacement);
  return (
    <>
      <ReplaceProgressCard fleet={fleet} />
      {hub !== null ? (
        <div data-welcome-hub-offer="" style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 8 }}>
          <p style={{ margin: 0 }}>{t("welcome.flow.hubOffer", { machine: hub.status.machine.name })}</p>
          <button type="button" data-welcome-move-hub="" style={secondaryButtonStyle} disabled={replacement.busy !== null} onClick={() => void takeOverHub(hub)}>
            {t("settings.account.recovery.moveHubAction")}
          </button>
          {/* The card above says it while it shows a result. */}
          {replacement.actionError !== null && replacement.status?.phase == null ? <p role="alert" style={{ margin: 0 }}><HostErrorText message={replacement.actionError} /></p> : null}
        </div>
      ) : null}
    </>
  );
}
