// GOAT 2 right-panel Device tab body.
// Mounts the lifted DevicePanel inside the [data-v1] boundary and AppAtomRegistryProvider.
// A thread running on another machine gets RemoteDeviceView instead: DevicePanel only reaches this machine's host, so
// its simulator list would be the wrong machine's; that machine's device state is read over Pen 2.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/devices.ts";
import type { ScopedThreadRef } from "@goat2/contracts";

import { DevicePanel } from "../components/device/DevicePanel";
import type { PreviewPanelMode } from "../components/preview/PreviewPanelShell";
import { selectThreadRightPanelState, useRightPanelStore, type RightPanelSurface } from "../rightPanelStore";
import { focusPanelTerminalAfterClose } from "../lib/terminalFocus";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { V1Boundary } from "../V1Boundary";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
import { RemoteDeviceView } from "./RemoteDeviceView";

export interface V1DeviceTabProps {
  readonly mode: PreviewPanelMode;
  readonly threadRef: ScopedThreadRef;
  readonly surface: Extract<RightPanelSurface, { kind: "device" }>;
  readonly visible: boolean;
}

export function V1DeviceTab(props: V1DeviceTabProps) {
  const remoteMachine = useRemoteThreadMachine(props.threadRef.threadId);
  const rawThreadId = threadKeyParts(props.threadRef.threadId)?.threadId ?? props.threadRef.threadId;
  const handleDismissSetup = () => {
    const store = useRightPanelStore.getState();
    const { activeSurfaceId } = selectThreadRightPanelState(store.byThreadKey, props.threadRef);
    store.closeSurface(props.threadRef, props.surface.id);
    focusPanelTerminalAfterClose(props.threadRef, activeSurfaceId);
  };

  return (
    <V1Boundary data-right-panel="device" className="flex min-h-0 flex-1 flex-col">
      {remoteMachine ? (
        <RemoteDeviceView machine={remoteMachine} threadId={rawThreadId} visible={props.visible} />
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
