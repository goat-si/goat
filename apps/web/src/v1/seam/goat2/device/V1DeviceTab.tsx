// GOAT 2 right-panel Device tab body (Stage 1: Local Mac iOS Simulator).
// Mounts the lifted DevicePanel inside the [data-v1] boundary and AppAtomRegistryProvider.
// A thread running on another machine gets a notice instead: this panel only reaches this machine's host, so its
// simulator list would be the wrong machine's (remote device view is a later host lane).
import type { ScopedThreadRef } from "@goat/contracts";
import type { MachineRef } from "@goat2/contracts-rs";

import { DevicePanel } from "../../../components/device/DevicePanel";
import type { PreviewPanelMode } from "../../../components/preview/PreviewPanelShell";
import { selectThreadRightPanelState, useRightPanelStore, type RightPanelSurface } from "../../../rightPanelStore";
import { focusPanelTerminalAfterClose } from "../../../lib/terminalFocus";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { V1Boundary } from "../../V1Boundary";
import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";

export interface V1DeviceTabProps {
  readonly mode: PreviewPanelMode;
  readonly threadRef: ScopedThreadRef;
  readonly surface: Extract<RightPanelSurface, { kind: "device" }>;
  readonly visible: boolean;
}

export function remoteDeviceMessage(machine: MachineRef): string {
  return `This thread runs on ${machine.name.trim() || machine.nodeId}. Device view for threads on other machines isn't available yet.`;
}

export function V1DeviceTab(props: V1DeviceTabProps) {
  const remoteMachine = useRemoteThreadMachine(props.threadRef.threadId);
  const handleDismissSetup = () => {
    const store = useRightPanelStore.getState();
    const { activeSurfaceId } = selectThreadRightPanelState(store.byThreadKey, props.threadRef);
    store.closeSurface(props.threadRef, props.surface.id);
    focusPanelTerminalAfterClose(props.threadRef, activeSurfaceId);
  };

  return (
    <V1Boundary data-right-panel="device" className="flex min-h-0 flex-1 flex-col">
      {remoteMachine ? (
        <div role="status" className="p-3 text-xs text-muted-foreground">
          {remoteDeviceMessage(remoteMachine)}
        </div>
      ) : (
        <AppAtomRegistryProvider>
          <DevicePanel
            mode={props.mode}
            threadRef={props.threadRef}
            surface={props.surface}
            visible={props.visible}
            onDismissSetup={handleDismissSetup}
          />
        </AppAtomRegistryProvider>
      )}
    </V1Boundary>
  );
}
