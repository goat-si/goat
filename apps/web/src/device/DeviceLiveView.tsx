// Show here transfers the live stream between panels so they never compete for the device’s single input connection.
import { useId, useState } from "react";

import { Button } from "~/components/ui/button";
import {
  claimDeviceLiveView,
  deviceLiveViewKey,
  useDeviceLiveViewOwner,
} from "~/device/deviceLiveViews";
import { useWebT } from "~/device/webI18n";
import { DeviceStreamView, type DeviceStreamViewProps } from "../components/device/DeviceStreamView";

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
