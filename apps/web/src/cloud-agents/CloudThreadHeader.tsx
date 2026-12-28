// The title bar of an open cloud session: the thread's own breadcrumb, and the way to the provider's page.
import { useSyncExternalStore } from "react";
import { ExternalLinkIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { HintTooltip } from "../HintTooltip.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { openExternalUrl } from "../surfaces.shell.ts";
import { ThreadHeaderBreadcrumb } from "../surfaces.threads.ts";
import { cloudSessionKey, type CloudSessionRef } from "../ui-state/uiState.ts";
import { V1Boundary } from "../V1Boundary";
import { pageUrl } from "./cloudGate.ts";
import { readCloudMarks, subscribeCloudMarks } from "./cloudMarks.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { useKnownCloudSessions } from "./cloudSessions.ts";
import "../i18n/groups/cloudAgents.ts";

interface Props { readonly client: HostClient; readonly sessionRef: CloudSessionRef }

const useSession = ({ client, sessionRef }: Props) =>
  useKnownCloudSessions(client).find((row) => row.session.id === sessionRef.id && (row.machine?.nodeId ?? null) === (sessionRef.machine?.nodeId ?? null))?.session ?? null;

export function CloudThreadBreadcrumb(props: Props) {
  const t = useWebT();
  const session = useSession(props);
  // The name a person gave the row.
  const marks = useSyncExternalStore(subscribeCloudMarks, readCloudMarks);
  if (!session) return null;
  const { label } = cloudProviderMeta(session.providerId);
  return <ThreadHeaderBreadcrumb project={session.repository?.split("/").pop() || label} title={marks[cloudSessionKey(props.sessionRef)]?.title || session.title || t("cloudAgents.session.untitled", { provider: label })} />;
}

export function CloudThreadPageButton(props: Props) {
  const t = useWebT();
  const session = useSession(props);
  const page = pageUrl(session?.url);
  if (!session || !page) return null;
  const label = t("cloudAgents.session.page", { provider: cloudProviderMeta(session.providerId).label });
  return (
    <V1Boundary style={{ display: "flex", alignItems: "center" }}>
      <HintTooltip label={label}>
        <Button variant="ghost" size="icon-sm" aria-label={label} data-cloud-header-page="" onClick={() => void openExternalUrl(page)}><ExternalLinkIcon className="size-4" /></Button>
      </HintTooltip>
    </V1Boundary>
  );
}
