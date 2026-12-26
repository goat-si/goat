// The dock and its Machines destination share one description of the current computer and fleet.
import { HintTooltip } from "../HintTooltip.tsx";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { ComputerChromeIcon } from "./BotChromeChips.tsx";
import { computersHubState, computersStatus } from "./computersStatus.ts";
import { fillCopy } from "./copy.ts";
import { useBotSidebarCopy } from "./sidebarCopy.ts";

function useHomeComputer() {
  const copy = useBotSidebarCopy();
  const feed = useFleetFeed();
  const everConnected = useHostSelector((s) => s.everConnected === true, Object.is);
  const connection = useHostSelector((s) => s.connection, Object.is);
  const { state } = useMachineIdentity();
  const identity = state.status === "ready" ? state.identity : null;
  const name = identity?.machineName?.trim() || identity?.ownerName?.trim() || copy.homeThisComputer;
  // Without the host link nothing is being checked, even when this window never had it.
  const away = connection !== "open" && connection !== "connecting";
  const status = away ? { text: copy.hubHostOffline, dot: "unknown" } : computersStatus(computersHubState(feed, everConnected), copy);
  return { name, status, label: fillCopy(copy.homeOwnerLabel, { name, status: status.text }) };
}

export function BotHomeOwner({ onOpenComputers }: { readonly onOpenComputers: () => void }) {
  const { label, status } = useHomeComputer();
  return (
    <HintTooltip label={label}>
      <button type="button" className="bh-icon-btn bh-owner" data-bot-home-owner="" aria-label={label} onClick={onOpenComputers}>
        <ComputerChromeIcon size={18} />
        <span className="bh-owner-dot" data-state={status.dot} aria-hidden="true" />
      </button>
    </HintTooltip>
  );
}

export function BotHomeComputerSummary() {
  const { name, status } = useHomeComputer();
  return (
    <div data-bot-home-computers="" className="bh-computer-summary">
      <bdi>{name}</bdi> · {status.text}
    </div>
  );
}
