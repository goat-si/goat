import { useAtomValue } from "@effect/atom-react";
import { hasRelayRoute } from "@goat2/client-runtime/connection";
import { useMemo } from "react";

import { environmentCatalog } from "../../connection/catalog";
import { useStoredHubEnvironment } from "../connection/useStoredHubEnvironment";
import { mobileEnvironmentHueKey, mobileEnvironmentHuesFromKey } from "./environmentHues";

export function useEnvironmentHues() {
  const catalog = useAtomValue(environmentCatalog.catalogValueAtom);
  const { storedHubId, loaded } = useStoredHubEnvironment();
  const key = loaded
    ? mobileEnvironmentHueKey(
        [...catalog.entries.entries()].map(([environmentId, entry]) => ({
          environmentId,
          isRelayManaged: hasRelayRoute(entry),
        })),
        storedHubId,
      )
    : null;
  return useMemo(
    () => (key === null ? new Map<string, string>() : mobileEnvironmentHuesFromKey(key)),
    [key],
  );
}
