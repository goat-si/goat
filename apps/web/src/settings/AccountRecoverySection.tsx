// Settings > Account, everything about moving to another computer: how a running replacement is doing, starting one from
// either side, removing the replaced computer, and the computers this one blocks.
import { useState } from "react";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { isReplaceRunning, refreshDeviceReplacement, useDeviceReplacement } from "../auth/deviceReplacementStore.ts";
import { hubToTakeOver, takeOverHub } from "../auth/hubTakeover.ts";
import { ReplaceProgressCard } from "../auth/ReplaceProgressCard.tsx";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { confirmDialog } from "../surfaces.ts";
import { BlockedJoinRequestsCard } from "./BlockedJoinRequestsCard.tsx";
import { RetireComputerDialog } from "./RetireComputerDialog.tsx";
import { CARD_STYLE, SECONDARY_BUTTON, disabledStyle } from "./projects/styles.tsx";

export interface AccountRecoverySectionProps {
  readonly fleet: FleetSnapshot | null;
  readonly fleetLive: boolean;
  readonly onReplace: () => void;
}

export function AccountRecoverySection({ fleet, fleetLive, onReplace }: AccountRecoverySectionProps) {
  const webT = useWebT();
  const replacement = useDeviceReplacement();
  const [retiring, setRetiring] = useState<string | null>(null);
  const [retireUnchecked, setRetireUnchecked] = useState(false);
  const running = isReplaceRunning(replacement.status);
  const hub = hubToTakeOver(fleet, replacement);
  const moveHub = async () => {
    if (hub === null) return;
    const ok = await confirmDialog(webT("settings.account.recovery.moveHubConfirm", { machine: hub.status.machine.name }));
    if (ok) await takeOverHub(hub);
  };
  // The host decides afresh on every read whether that computer may go.
  const retire = async (nodeId: string) => {
    setRetireUnchecked(false);
    const latest = await refreshDeviceReplacement();
    if (latest === null) setRetireUnchecked(true);
    if (latest?.canRetirePrevious === true && latest.replacingNodeId === nodeId) setRetiring(nodeId);
  };
  return (
    <>
      <ReplaceProgressCard fleet={fleet} onRetire={(nodeId) => void retire(nodeId)} />
      {retireUnchecked ? (
        <p role="alert" data-retire-unchecked="" style={{ ...text(12, "var(--signal-danger, var(--goat2-danger))"), margin: 0 }}>{webT("hostError.noAnswer")}</p>
      ) : null}
      {running ? null : <section aria-label={webT("authGate.recovery.repTitle")} data-account-replace-row="" style={{ ...CARD_STYLE, flexDirection: "row", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap" }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, flex: "1 1 240px", minWidth: 0 }}>
          <span style={text(13, INK, 600)}>{webT("authGate.recovery.repTitle")}</span>
          <span style={text(12, MUTED)}>{webT("settings.account.recovery.replaceDetail")}</span>
          {hub !== null ? <span style={text(12, MUTED)}>{webT("settings.account.recovery.moveHubDetail", { machine: hub.status.machine.name })}</span> : null}
          {replacement.actionError !== null && replacement.status?.phase == null ? (
            <span role="alert" style={text(12, "var(--signal-danger, var(--goat2-danger))")}><HostErrorText message={replacement.actionError} /></span>
          ) : null}
        </div>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {hub !== null ? (
            <button type="button" data-account-move-hub="" disabled={replacement.busy !== null} onClick={() => void moveHub()} style={{ ...SECONDARY_BUTTON, ...disabledStyle(replacement.busy !== null) }}>
              {webT("settings.account.recovery.moveHubAction")}
            </button>
          ) : null}
          <button type="button" data-account-replace-computer="" onClick={onReplace} style={SECONDARY_BUTTON}>
            {webT("settings.account.recovery.replaceAction")}
          </button>
        </div>
      </section>}
      <BlockedJoinRequestsCard />
      {retiring !== null ? <RetireComputerDialog nodeId={retiring} fleet={fleet} live={fleetLive} onClose={() => setRetiring(null)} /> : null}
    </>
  );
}
