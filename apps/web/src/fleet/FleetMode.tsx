// Fleet mode (lane R-E, Paper M7): the rail's Machines button opens it; the Machines sidebar and the Fleet screen are
// v1-boundary surfaces over the host's fleet feed.
import type { ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { V1Boundary, V1FleetScreen, V1FleetSidebar } from "@v1/surfaces";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { useFleetFeed } from "./useFleetFeed.ts";
import { useState } from "react";

/** Settings > Machines (settings configure, the rail operates: Paper "Rule · Settings configures, rail operates"). */
export const SETTINGS_MACHINES_PATH = "/settings/machines";

export function FleetMode(props: { readonly ui: UiState; readonly setUi: UiStore["set"]; readonly top: ReactNode; readonly rail: ReactNode }) {
  const { ui, setUi } = props;
  const feed = useFleetFeed();
  const [selected, setSelected] = useState<string | null>(null);
  const openSettings = () => setUi({ mode: "settings", settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: {} });
  const sidebar = ui.sidebarOpen
    ? <V1Boundary data-fleet-sidebar="" style={{ display: "flex", height: "100%" }}>
      <V1FleetSidebar snapshot={feed.snapshot} live={feed.live} unavailable={feed.unavailable} selectedMachineId={selected} onSelectMachine={setSelected} onOpenSettings={openSettings} />
    </V1Boundary>
    : null;
  return (
    <P.Frame top={props.top} rail={props.rail} sidebar={sidebar}
      main={<V1Boundary data-fleet-main="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, height: "100%" }}>
        <V1FleetScreen snapshot={feed.snapshot} unavailable={feed.unavailable} live={feed.live}
          tab={ui.fleetTab ?? "table"} onTab={(tab) => setUi({ fleetTab: tab })}
          selectedMachineId={selected} onSelectMachine={setSelected} onOpenSettings={openSettings} />
      </V1Boundary>} />
  );
}
