import { deferredSurface } from "../deferredSurface.ts";

// Deferred out of the entry and first-frame closures: renders null until the host reports active
// remote live-view sessions after connect.
const DeferredRemoteViewerIndicator = deferredSurface<Record<string, never>>(
  () => import("./RemoteViewerIndicatorImpl.tsx").then((m) => m.RemoteViewerIndicatorImpl),
  { failed: () => null },
);

export const RemoteViewerIndicator = Object.assign(
  function RemoteViewerIndicator() {
    return <DeferredRemoteViewerIndicator />;
  },
  { preload: () => DeferredRemoteViewerIndicator.preload() },
);
