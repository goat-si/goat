// Deferred wrapper for the one-time Dev-to-Nightly/Release import banner (N10) so its UI and onboarding styles stay
// off the first-frame entry bundle unless the host actually advertises an active `offerPrompt`.
import { useState } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { useClient } from "../host/HostProvider.tsx";
import { useDevImportStatus } from "../host/devImport.ts";

const LazyDevImportOfferBanner = deferredSurface<object>(
  () => import("./DevImportOfferBanner.tsx").then((m) => m.DevImportOfferBanner),
  { failed: () => null },
);

export function DevImportOfferBanner() {
  const client = useClient();
  const status = useDevImportStatus(client);
  const [activated, setActivated] = useState(false);
  if (status?.offerPrompt === true && !activated) setActivated(true);
  return activated || status?.offerPrompt === true ? <LazyDevImportOfferBanner /> : null;
}
