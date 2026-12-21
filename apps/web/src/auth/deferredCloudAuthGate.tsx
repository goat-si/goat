// Lazy chunk boundary for CloudAuthGate: signed-in sessions never mount the gate, so its UI, diagnostics banner,
// and onboarding styles stay off the first-frame JS bundle until an auth/waitlist/mesh-join gate is actually shown.
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import type { CloudAuthGateProps } from "./CloudAuthGate.tsx";

export const DeferredCloudAuthGate = deferredSurface<CloudAuthGateProps>(
  () => import("./CloudAuthGate.tsx").then((m) => m.CloudAuthGate),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);
