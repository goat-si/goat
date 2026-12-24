import { DeviceLoadingFrame } from "~/components/device/DeviceLoadingView";
import type { DeviceCurtain } from "./physicalStreamErrors";
import { useWebT } from "~/device/webI18n";

const CURTAIN_TEXT = {
  privacy: { title: "deviceUi.curtainPrivacyTitle", body: "deviceUi.curtainPrivacyBody" },
  lock_unknown: { title: "deviceUi.curtainLockUnknownTitle", body: "deviceUi.curtainLockUnknownBody" },
  locked: { title: "deviceUi.curtainLockedTitle", body: "deviceUi.curtainLockedBody" },
  paused: { title: "deviceUi.curtainPausedTitle", body: "deviceUi.curtainPausedBody" },
} as const satisfies Record<DeviceCurtain, { title: string; body: string }>;

/** The host holds the picture back on purpose: says why and how it returns. Not a failure, and nothing is loading. */
export function DeviceCurtainView(props: { readonly curtain: DeviceCurtain }) {
  const t = useWebT();
  const text = CURTAIN_TEXT[props.curtain];
  return (
    <DeviceLoadingFrame role="status">
      <div data-device-curtain={props.curtain} className="space-y-1">
        <p className="text-sm font-medium [&:lang(ko)]:break-keep">{t(text.title)}</p>
        <p className="text-xs text-muted-foreground [&:lang(ko)]:break-keep">{t(text.body)}</p>
      </div>
    </DeviceLoadingFrame>
  );
}
