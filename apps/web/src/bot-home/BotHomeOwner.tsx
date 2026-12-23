// The top left of Bot Home: whose home this is and whether its computers answer. It opens Settings > Machines.
import { HintTooltip } from "../HintTooltip.tsx";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import { avatarInitial, useMachineIdentity } from "../identity/machineIdentity.ts";
import { ComputerChromeIcon } from "./BotChromeChips.tsx";
import { computersStatus } from "./ConnectHub.tsx";
import { computersHubState } from "./connectStatus.ts";
import { fillCopy } from "./copy.ts";
import { useBotSidebarCopy } from "./sidebarCopy.ts";

export function BotHomeOwner({ onOpenComputers }: { readonly onOpenComputers: () => void }) {
  const copy = useBotSidebarCopy();
  const feed = useFleetFeed();
  const everConnected = useHostSelector((s) => s.everConnected === true, Object.is);
  const connection = useHostSelector((s) => s.connection, Object.is);
  const { state } = useMachineIdentity();
  const identity = state.status === "ready" ? state.identity : null;
  const owner = identity?.ownerName?.trim() || null;
  const name = owner ?? (identity?.machineName?.trim() || copy.homeThisComputer);
  // Without the host link nothing is being checked, even when this window never had it.
  const away = connection !== "open" && connection !== "connecting";
  const status = away ? { text: copy.hubHostOffline, dot: "unknown" } : computersStatus(computersHubState(feed, everConnected), copy);
  return (
    <HintTooltip label={copy.hubComputers}>
      <button type="button" className="bh-owner" data-bot-home-owner="" aria-label={fillCopy(copy.homeOwnerLabel, { name, status: status.text })} onClick={onOpenComputers}>
        <span className="bh-owner-mark" aria-hidden="true">
          {owner ? avatarInitial(owner) : <ComputerChromeIcon size={15} />}
          <span className="bh-owner-dot" data-state={status.dot} />
        </span>
        <span className="bh-owner-text">
          <span className="bh-owner-name">{name}</span>
          <span className="bh-owner-status">{status.text}</span>
        </span>
      </button>
    </HintTooltip>
  );
}
