// Thread details: one row while a server of the thread's project runs. It leads to the project's servers.
import { isActiveProjectServer } from "@goat2/client";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl";
import { THREAD_DETAILS_PANEL_ICON_CLASS, THREAD_DETAILS_PANEL_LABEL_CLASS } from "../components/chat/threadDetailsPanelStyles";
import { ServerIcon } from "../components/solar";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import { PROJECT_SERVERS_ANCHOR, useProjectServers, type ProjectServersClient } from "./projectServersStore.ts";
import "../i18n/groups/projectServers.ts";

export function ThreadServersRow({ client, projectId, onOpen }: { readonly client: ProjectServersClient; readonly projectId: string; readonly onOpen: (hash: string) => void }) {
  const t = useWebT();
  const active = useProjectServers(client, projectId).servers?.filter(isActiveProjectServer) ?? [];
  const [first] = active;
  if (!first) return null;
  return (
    <ThreadDetailsControl part="row" data-thread-servers-row="" onClick={() => onOpen(PROJECT_SERVERS_ANCHOR)}>
      <ServerIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
      <span className={cn("min-w-0 flex-1 truncate", THREAD_DETAILS_PANEL_LABEL_CLASS)}>
        {active.length === 1 ? t("projectServers.threadOne", { name: first.name }) : t("projectServers.threadOther", { count: active.length })}
      </span>
    </ThreadDetailsControl>
  );
}
