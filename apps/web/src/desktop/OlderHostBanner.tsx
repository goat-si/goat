import { useSyncExternalStore } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { desktopHostEndpoint, subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { syncDocumentPlatformAttribute } from "../lib/platform.ts";
import type { OlderHostBannerImplProps } from "./OlderHostBannerImpl.tsx";

// Stamp document.documentElement[data-platform] synchronously before the first React frame
// across both the main workspace and popout routes (OlderHostBanner is statically imported by main.tsx).
syncDocumentPlatformAttribute();

const subscribe = (notify: () => void) => subscribeDesktopHostEndpoint(notify);
const getServiceVersion = () => desktopHostEndpoint()?.serviceVersion;

const DeferredOlderHostBannerImpl = deferredSurface<OlderHostBannerImplProps>(
  () => import("./OlderHostBannerImpl.tsx").then((m) => m.OlderHostBannerImpl),
  { failed: () => null },
);

export function OlderHostBanner() {
  const host = useSyncExternalStore(subscribe, getServiceVersion, getServiceVersion);
  if (!host || typeof window === "undefined" || !window.goat2Desktop?.getUpdateState) return null;
  return <DeferredOlderHostBannerImpl host={host} />;
}
