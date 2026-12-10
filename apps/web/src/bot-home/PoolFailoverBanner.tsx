// The Pool's failover notice in the Bot home's main bot chat (W2-Pool Step 3, host_status.poolBrain.failover): the primary
// computer is asleep or offline, and another desktop answers for the main bot meanwhile (or none can). Dismiss hides
// this failover here and in the tray; the next failover (a new brain lease) shows again. Nothing is drawn with the Pool
// off or while no failover is on.
import type { PoolFailoverNotice } from "@goat2/contracts-rs";
import { useClient } from "../host/HostProvider.tsx";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { fillCopy } from "./copy.ts";
import { poolMachineName, poolMachinesFromFleet } from "@goat2/client/pool-brain";
import { dismissFailover, usePoolBrain, useVisibleFailover } from "./poolBrain.ts";
import { usePoolCopy } from "./poolCopy.ts";

export interface PoolFailoverBannerProps {
  readonly notice: PoolFailoverNotice;
  readonly nameOf: (nodeId: string) => string;
  readonly onDismiss: (id: string) => void;
}

export function PoolFailoverBanner({ notice, nameOf, onDismiss }: PoolFailoverBannerProps) {
  const copy = usePoolCopy();
  const sleeping = nameOf(notice.sleepingMachine);
  const text = notice.answeredBy
    ? fillCopy(copy.failoverStandIn, { sleeping, answering: nameOf(notice.answeredBy) })
    : fillCopy(copy.failoverNobody, { sleeping });
  return (
    <div
      role="status"
      data-pool-failover={notice.id}
      style={{ alignItems: "center", boxSizing: "border-box", display: "flex", gap: 8, margin: "0 auto", maxWidth: 700, padding: "6px 24px", width: "100%" }}
    >
      <span data-pool-failover-text="" style={{ color: "var(--goat2-muted)", flex: "1 1 0%", fontSize: 12, lineHeight: "16px", minWidth: 0 }}>
        {text}
      </span>
      <button
        type="button"
        className="bh-button"
        data-variant="quiet"
        data-pool-failover-dismiss=""
        aria-label={copy.failoverDismissLabel}
        onClick={() => onDismiss(notice.id)}
      >
        {copy.failoverDismiss}
      </button>
    </div>
  );
}

function HostPoolFailoverBannerBody({ notice }: { readonly notice: PoolFailoverNotice }) {
  const feed = useFleetFeed();
  return <PoolFailoverBanner notice={notice} nameOf={(nodeId) => poolMachineName(poolMachinesFromFleet(feed.snapshot), nodeId)} onDismiss={dismissFailover} />;
}

/** The banner on the live host: only while host_status.poolBrain carries a failover not yet dismissed. */
export function HostPoolFailoverBanner() {
  const notice = useVisibleFailover(usePoolBrain(useClient()));
  return notice ? <HostPoolFailoverBannerBody notice={notice} /> : null;
}
