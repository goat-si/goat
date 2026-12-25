// "Move to project…" in a thread's details panel, opened from its header (#7315). The dialog has its own chunk.
import { useState } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl";
import { THREAD_DETAILS_PANEL_ICON_CLASS, THREAD_DETAILS_PANEL_LABEL_CLASS } from "../components/chat/threadDetailsPanelStyles";
import { FolderIcon } from "../components/solar";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import { openMoveToProject } from "../sidebar/threadMenu";

export function MoveToProjectRow({ client, card }: { readonly client: Pick<HostClient, "command" | "getSnapshot">; readonly card: ThreadCard }) {
  const t = useWebT();
  const [error, setError] = useState<string | null>(null);
  return <>
    <ThreadDetailsControl part="row" data-move-to-project-row="" onClick={() => { setError(null); openMoveToProject(client, card, setError); }}>
      <FolderIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
      <span className={cn("min-w-0 flex-1", THREAD_DETAILS_PANEL_LABEL_CLASS)}>{t("threadMenu.moveToProject")}</span>
    </ThreadDetailsControl>
    {error ? <p role="alert" className="px-2.5 my-1 text-xs text-destructive">{error}</p> : null}
  </>;
}
