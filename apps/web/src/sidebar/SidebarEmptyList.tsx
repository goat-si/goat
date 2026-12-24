import type { CSSProperties } from "react";
import type { HostClient } from "../host/client.ts";
import { EmptyList } from "../components/ui/empty.tsx";
import { useOptionalHostSelector } from "../host/HostProvider.tsx";
import { cardsSettled } from "../host/store.ts";
import { useWebT } from "../i18n/index.ts";

const INSET = { flexShrink: 0, "--empty-list-inset": "14px" } as CSSProperties;

/** An empty list says so only once the host has sent every card, never while they are still arriving. */
export function SidebarEmptyList({ client }: { readonly client: HostClient | null }) {
  const t = useWebT();
  const cardsArrived = useOptionalHostSelector(client, (s) => cardsSettled(s.state), false, Object.is);
  return cardsArrived ? <EmptyList style={INSET}>{t("sidebar.status.empty")}</EmptyList> : null;
}
