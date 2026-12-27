// Only this deferred watcher needs the connector and OAuth stores.
import { useEffect } from "react";
import { useHostSelector } from "../host/HostProvider.tsx";
import { appEntries, needsLoginAgain } from "./appConnectionsModel.ts";
import { useAppConnectionsState } from "./appConnectionsOpen.ts";
import { useAppConnectionsData } from "./appConnectionsStore.ts";

export function AppConnectionsButtonLive({ onChange }: { readonly onChange: (attention: boolean) => void }) {
  const live = useHostSelector((s) => s.connection === "open", Object.is);
  const { flows } = useAppConnectionsState();
  const { connectors, oauth } = useAppConnectionsData(live);
  const attention = needsLoginAgain(appEntries(connectors.data, oauth.connections, flows));
  useEffect(() => onChange(attention), [attention, onChange]);
  return null;
}
