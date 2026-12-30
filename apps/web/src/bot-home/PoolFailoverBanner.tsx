// Dismissal covers both chat and tray until the next brain lease.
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
      data-composer-lane=""
      style={{ alignItems: "center", display: "flex", gap: 8, paddingBlock: 6 }}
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

export function HostPoolFailoverBanner() {
  const notice = useVisibleFailover(usePoolBrain(useClient()));
  return notice ? <HostPoolFailoverBannerBody notice={notice} /> : null;
}
