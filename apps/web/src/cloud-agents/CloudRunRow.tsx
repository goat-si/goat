// A thread's cloud session, as one quiet row of its timeline. It shows what is known and opens the session on a press.
import { useEffect } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { CloudStateMark } from "./CloudStateMark.tsx";
import { readCloudSession } from "./cloudAgentClient.ts";
import { openCloudDialog } from "./cloudDialogs.ts";
import { cloudState } from "./cloudLifecycle.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { keepCloudSession, useKnownCloudSessions } from "./cloudSessions.ts";
import type { CloudThreadLink } from "./cloudThreadLinks.ts";
import "../i18n/groups/cloudAgents.ts";

export function CloudRunRow({ link }: { readonly link: CloudThreadLink }) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const session = useKnownCloudSessions(client).find((row) => row.session.id === link.session)?.session;
  // ratchet-allow react-effect-hooks -- reads the host's own record once when the sidebar's list does not have the session; no provider is asked.
  useEffect(() => {
    if (client && !session) void readCloudSession(client, link.session, link.machine, false).then((answer) => { if (answer.ok) keepCloudSession(client, link.machine, answer.value); });
  }, [client, link]);
  const { label, driver } = cloudProviderMeta(link.provider);
  return (
    <div className="flex min-w-0 items-center gap-2 py-1 text-[13px]" data-cloud-run-row={link.session}>
      <ProviderGlyph driver={driver} size={14} />
      <span className="min-w-0 truncate">{t("cloudAgents.timeline.handedOff", { provider: label })}</span>
      {session ? <span className="inline-flex shrink-0 items-center gap-1.5 text-muted-foreground"><CloudStateMark lifecycle={session.lifecycle} />{t(cloudState(session.lifecycle).label)}</span> : null}
      {client ? <button type="button" onClick={() => openCloudDialog({ kind: "session", client, id: link.session, machine: link.machine })}
        className="shrink-0 cursor-pointer rounded-xs underline underline-offset-2 outline-none focus-visible:ring-2 focus-visible:ring-ring">{t("cloudAgents.session.open")}</button> : null}
    </div>
  );
}
