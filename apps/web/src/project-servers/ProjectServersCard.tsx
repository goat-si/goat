// Project details: the local servers that agents started for the project.
import { useState } from "react";
import type { ProjectServer, ProjectServerAction } from "@goat2/contracts-rs";
import { isActiveProjectServer } from "@goat2/client";
import { Menu, MenuCheckboxItem, MenuItem, MenuPopup, MenuSeparator, MenuTrigger } from "../components/ui/menu.tsx";
import { EllipsisIcon } from "../components/solar/index.tsx";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { CommandResult } from "../host/wire.ts";
import { isHostedWeb } from "../hosted/hostedHttp.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useRelativeElapsedMs } from "../hooks/useRelativeTimeState.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { CARD_STYLE, CardHeader, FactRow, MONO_TEXT, SECONDARY_BUTTON, StatusPill, disabledStyle, type PillTone } from "../settings/projects/styles.tsx";
import { confirmDialog, openExternalUrl, projectSettingsToast } from "../surfaces.ts";
import { formatRelativeElapsed } from "../timestampFormat.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { ProjectServerLogs } from "./ProjectServerLogs.tsx";
import { PROJECT_SERVERS_ANCHOR, changeProjectServers, refreshProjectServers, useProjectServers, useProjectServersFlag, type ProjectServersClient } from "./projectServersStore.ts";
import { STATUS_KEY, addressText, endedText, memoryText } from "./serverText.ts";
import "../i18n/groups/projectServers.ts";

const TONE: Readonly<Record<ProjectServer["status"], PillTone>> = { starting: "muted", running: "ready", stopped: "muted", crashed: "danger" };
const ONE_LINE = { overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" } as const;

function ServerRow({ client, server, isFirst, onLogs }: {
  readonly client: ProjectServersClient; readonly server: ProjectServer; readonly isFirst: boolean; readonly onLogs: () => void;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const [busy, setBusy] = useState(false);
  const { name, projectId, serverId } = server;
  const isActive = isActiveProjectServer(server);
  const used = formatRelativeElapsed(useRelativeElapsedMs(new Date(server.lastUsedAtMs).toISOString()) ?? 0, locale);

  const run = async (send: () => Promise<CommandResult>, removed?: string) => {
    setBusy(true);
    const answer = await changeProjectServers(client, projectId, send, removed);
    setBusy(false);
    if (!answer.ok) projectSettingsToast("error", t("projectServers.failed", { name }), localizeHostError(answer.message));
    return answer;
  };
  const act = (action: ProjectServerAction) => run(() => client.projectServerAction(serverId, action), action === "remove" ? serverId : undefined);
  const open = async () => {
    // The host counts it as use and answers with the address as it is now.
    const answer = await act("open");
    const url = answer.ok ? answer.value.servers[0]?.url : undefined;
    if (url) await openExternalUrl(url).catch((error: unknown) => projectSettingsToast("error", t("projectServers.failed", { name }), error instanceof Error ? error.message : undefined));
  };
  const remove = async () => {
    if (await confirmDialog(t("projectServers.removeConfirm", { name }), { variant: "destructive" })) await act("remove");
  };
  // The hosted web may run on any device, and the address is a loopback address of the host.
  const isElsewhere = isHostedWeb();
  const isOpenOff = busy || isElsewhere || server.status === "starting";

  return (
    <div role="listitem" data-project-server={serverId} data-status={server.status} aria-busy={busy}
      style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "8px 16px", ...(isFirst ? {} : { borderTop: "1px solid " + LINE, paddingTop: 14 }) }}>
      <div style={{ display: "flex", flex: "1 1 260px", flexDirection: "column", gap: 3, minWidth: 0 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
          <span style={{ ...text(13, INK, 500), ...ONE_LINE }}>{name}</span>
          <StatusPill data-project-server-status="" label={t(STATUS_KEY[server.status])} tone={TONE[server.status]} dot={server.status === "running" || server.status === "crashed"} />
        </div>
        <div style={{ ...text(12, MUTED), ...MONO_TEXT, ...ONE_LINE }}>{addressText(server.url)} · {server.command}</div>
        <FactRow>
          {server.keepRunning ? <StatusPill data-project-server-kept="" label={t("projectServers.kept")} /> : null}
          <span style={text(12, MUTED)}>{endedText(server, locale) ?? t("projectServers.used", { time: [used.value, used.suffix].filter(Boolean).join(" ") })}</span>
          {server.rssBytes === undefined ? null : <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>{memoryText(server.rssBytes, locale)}</span>}
        </FactRow>
      </div>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        {isActive ? (
          <HintTooltip label={isElsewhere ? t("projectServers.openElsewhere") : null} describe>
            <button type="button" data-project-server-open="" aria-label={t("projectServers.openAria", { name })} aria-disabled={isOpenOff} onClick={() => { if (!isOpenOff) void open(); }} style={{ ...SECONDARY_BUTTON, ...(isOpenOff ? { color: FAINT, cursor: "default" } : {}) }}>{t("projectServers.open")}</button>
          </HintTooltip>
        ) : (
          <button type="button" data-project-server-start="" aria-label={t("projectServers.restartAria", { name })} disabled={busy} onClick={() => void act("restart")} style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}>{t("projectServers.restart")}</button>
        )}
        <button type="button" data-project-server-logs="" aria-label={t("projectServers.logsAria", { name })} onClick={onLogs} style={SECONDARY_BUTTON}>{t("projectServers.logs")}</button>
        <Menu>
          <MenuTrigger data-project-server-menu="" aria-label={t("projectServers.moreAria", { name })} disabled={busy}
            className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md border-0 bg-transparent p-0 text-muted-foreground outline-none hover:bg-(--surface-row-hover) hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring data-popup-open:bg-(--surface-row-hover) disabled:cursor-default disabled:opacity-55">
            <EllipsisIcon aria-hidden="true" className="size-4" />
          </MenuTrigger>
          <MenuPopup align="end" className="w-72">
            <MenuCheckboxItem variant="switch" data-project-server-keep="" checked={server.keepRunning} closeOnClick onCheckedChange={(keep) => void run(() => client.setProjectServerKeepRunning(serverId, keep))}>
              <span className="block">{t("projectServers.keepRunning")}</span>
              <span className="block text-xs leading-[1.4] text-muted-foreground">{t("projectServers.keepRunningHint")}</span>
            </MenuCheckboxItem>
            <MenuSeparator />
            <MenuItem data-project-server-restart="" onClick={() => void act("restart")}>{t("projectServers.restart")}</MenuItem>
            <MenuItem data-project-server-stop="" disabled={!isActive} onClick={() => void act("stop")}>{t("projectServers.stop")}</MenuItem>
            <MenuItem data-project-server-remove="" variant="destructive" onClick={() => void remove()}>{t("projectServers.remove")}</MenuItem>
          </MenuPopup>
        </Menu>
      </div>
    </div>
  );
}

function ServersCard({ client, projectId }: { readonly client: ProjectServersClient; readonly projectId: string }) {
  const t = useWebT();
  const { servers, error } = useProjectServers(client, projectId);
  const [stopping, setStopping] = useState(false);
  const [logsOf, setLogsOf] = useState<string | null>(null);
  const active = servers?.filter(isActiveProjectServer) ?? [];
  // A temporary web session gets no answer from the host, and needs no word about it on every project.
  if (servers === null && isHostedWeb()) return null;

  const stopAll = async () => {
    if (active.some((server) => server.keepRunning) && !(await confirmDialog(t("projectServers.stopAllConfirm")))) return;
    setStopping(true);
    const answer = await changeProjectServers(client, projectId, () => client.stopAllProjectServers(projectId));
    setStopping(false);
    if (!answer.ok) projectSettingsToast("error", t("projectServers.stopAllFailed"), localizeHostError(answer.message));
  };

  return (
    <V1Boundary id={PROJECT_SERVERS_ANCHOR} data-project-servers={projectId} style={CARD_STYLE}>
      <CardHeader title={t("projectServers.title")} description={t("projectServers.description")}
        action={active.length > 1 ? (
          <button type="button" data-project-servers-stop-all="" disabled={stopping} onClick={() => void stopAll()} style={{ ...SECONDARY_BUTTON, ...disabledStyle(stopping) }}>{t("projectServers.stopAll")}</button>
        ) : null} />
      {error === null ? null : (
        <div role="alert" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, ...text(12, MUTED) }}>
          <span>{t("projectServers.loadFailed")} {localizeHostError(error)}</span>
          <button type="button" data-project-servers-retry="" onClick={() => void refreshProjectServers(client, projectId)} style={SECONDARY_BUTTON}>{t("projectServers.retry")}</button>
        </div>
      )}
      {servers === null ? (error === null ? <p role="status" style={{ ...text(12, MUTED), margin: 0 }}>{t("projectServers.loading")}</p> : null)
        : servers.length === 0 ? <p data-project-servers-empty="" style={{ ...text(12, MUTED), margin: 0 }}>{t("projectServers.empty")}</p>
          : (
            <div role="list" aria-label={t("projectServers.title")} style={{ display: "flex", flexDirection: "column", gap: 14 }}>
              {servers.map((server, index) => <ServerRow key={server.serverId} client={client} server={server} isFirst={index === 0} onLogs={() => setLogsOf(server.serverId)} />)}
            </div>
          )}
      <ProjectServerLogs client={client} server={servers?.find((server) => server.serverId === logsOf) ?? null} onClose={() => setLogsOf(null)} />
    </V1Boundary>
  );
}

export function ProjectServersCard({ projectId }: { readonly projectId: string }) {
  const client = useOptionalHostClient();
  const isServed = useProjectServersFlag(client);
  return client && isServed ? <ServersCard client={client} projectId={projectId} /> : null;
}
