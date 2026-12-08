// UI-01: one live view per device. Two right panels can be on screen together (a thread pane and a bot pane in the
// workspace) and both can show the same device; each DeviceStreamView would open its own stream and fight over the
// device's single input connection. The visible view shown last holds the device (seam/goat2/device/deviceLiveViews);
// the others say where it is and can take it back with Show here.
import { useId, useState } from "react";

import { Button } from "~/components/ui/button";
import {
  claimDeviceLiveView,
  deviceLiveViewKey,
  useDeviceLiveViewOwner,
} from "~/seam/goat2/device/deviceLiveViews";
import { useWebT } from "~/seam/goat2/device/webI18n";
import { DeviceStreamView, type DeviceStreamViewProps } from "../../../components/device/DeviceStreamView";

export function DeviceLiveView(props: DeviceStreamViewProps) {
  const t = useWebT();
  const ownViewId = useId();
  const viewId = props.viewId ?? ownViewId;
  const key = deviceLiveViewKey(props.environmentId, props.hostId, props.deviceId);
  const owner = useDeviceLiveViewOwner(key);
  const elsewhere = props.visible && owner !== null && owner !== viewId;
  return (
    <>
      {props.visible ? <DeviceLiveClaim key={`${key}\u0000${viewId}`} deviceKey={key} viewId={viewId} /> : null}
      {elsewhere ? (
        <div
          data-device-live-elsewhere=""
          role="status"
          className="flex size-full min-h-0 flex-col items-center justify-center gap-2 p-4 text-center text-xs text-muted-foreground [html:lang(ko)_&]:break-keep"
        >
          <p>{t("deviceUi.liveElsewhere", { device: props.deviceName ?? t("deviceUi.thisDevice") })}</p>
          <Button size="xs" variant="outline" onClick={() => claimDeviceLiveView(key, viewId)}>
            {t("deviceUi.showHere")}
          </Button>
        </div>
      ) : (
        <DeviceStreamView {...props} viewId={viewId} />
      )}
    </>
  );
}

/** Holds the claim while mounted; keyed by device and view, so its ref callback never changes and never re-claims. */
function DeviceLiveClaim(props: { readonly deviceKey: string; readonly viewId: string }) {
  const [claimRef] = useState(
    () => (node: HTMLSpanElement | null) => (node ? claimDeviceLiveView(props.deviceKey, props.viewId) : undefined),
  );
  return <span ref={claimRef} hidden data-device-live-claim="" />;
}
