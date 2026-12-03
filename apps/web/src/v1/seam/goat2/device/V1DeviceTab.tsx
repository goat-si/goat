// GOAT 2 right-panel Device tab body (Stage 1: Local Mac iOS Simulator).
// Mounts the lifted DevicePanel inside the [data-v1] boundary and AppAtomRegistryProvider.
import type { ScopedThreadRef } from "@goat/contracts";

import { DevicePanel } from "../../../components/device/DevicePanel";
import type { PreviewPanelMode } from "../../../components/preview/PreviewPanelShell";
import { selectThreadRightPanelState, useRightPanelStore, type RightPanelSurface } from "../../../rightPanelStore";
import { focusPanelTerminalAfterClose } from "../../../lib/terminalFocus";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { V1Boundary } from "../../V1Boundary";

export interface V1DeviceTabProps {
  readonly mode: PreviewPanelMode;
  readonly threadRef: ScopedThreadRef;
  readonly surface: Extract<RightPanelSurface, { kind: "device" }>;
  readonly visible: boolean;
}

export function V1DeviceTab(props: V1DeviceTabProps) {
  const handleDismissSetup = () => {
    const store = useRightPanelStore.getState();
    const { activeSurfaceId } = selectThreadRightPanelState(store.byThreadKey, props.threadRef);
    store.closeSurface(props.threadRef, props.surface.id);
    focusPanelTerminalAfterClose(props.threadRef, activeSurfaceId);
  };

  return (
    <V1Boundary data-right-panel="device" className="flex min-h-0 flex-1 flex-col">
      <AppAtomRegistryProvider>
        <DevicePanel
          mode={props.mode}
          threadRef={props.threadRef}
          surface={props.surface}
          visible={props.visible}
          onDismissSetup={handleDismissSetup}
        />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}
