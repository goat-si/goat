import { CardPreview } from "./CardPreview.tsx";
import "./i18n/groups/settings.ts";
import { HostErrorText } from "./i18n/HostErrorText";
// Settings › Skills & MCP page (/settings/integrations):
// - AgentToolsSection (agentToolListing, enableAgentThemeWrites, disabledBuiltInSkills via HostSettings / update_settings)
// - McpServersSection (external MCP server validation, supported SDK badges, and secret-store-backed CRUD)
// - GlobalSkillsSection (<dataDir>/skills rescan, enable/disable toggle, and symlink-safe remove)
import type {
  AgentToolListing,
  BuiltInSkillName,
  GlobalSkillEntry,
  HostSettingsReadIssue,
  McpServerConfig,
  McpServerInput,
} from "@goat2/contracts-rs";
import { Fragment, useState } from "react";
import { HintTooltip } from "./HintTooltip.tsx";
import { useWebLocale, useWebT } from "./i18n/index.ts";
import {
  SettingsPageContainer,
  SettingsRow,
  SettingsSection,
} from "./components/settings/settingsLayout";
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "./components/ui/alert-dialog";
import { Button } from "./components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "./components/ui/dialog";
import { Input } from "./components/ui/input";
import { Label } from "./components/ui/label";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "./components/ui/select";
import { Switch } from "./components/ui/switch";
import { Textarea } from "./components/ui/textarea";
import { confirmWithDialogFallback } from "./confirmDialog.ts";
import { randomUUID } from "./lib/utils";
import { FallbackToastProviders } from "./V1AppRootOverlay";
import { McpOAuthRow, useCopyStatus } from "./McpOAuthRow";
import { ConnectorsHubSection } from "./settings/connectors/ConnectorsHubSection.tsx";
import { WorkspaceTransferSection } from "./settings/connectors/WorkspaceTransferSection.tsx";
import { StatusPill } from "./settings/projects/styles.tsx";
import { useSettingsMachineScope, type ResolvedSettingsMachineScope } from "./settings/settingsScope.tsx";
import { useHostSkillsMcpSettings, type HostSkillsMcpState } from "./skillsMcpHost";
import {
  AGENT_TOOL_LISTING_LABEL_KEYS,
  SECRET_REDACTED,
  agentToolListingLabel,
  draftFor,
  getBuiltInSkillItems,
  goatMcpProviderName,
  inputFromDraft,
  safeUrlOrigin,
  supportedSdkBadges,
  toggleConfigToInput,
  type McpDraft,
} from "./skillsMcpLogic";
import { useImeSafeFormProps } from "./ui-state/imeForm.ts";

const AGENT_TOOL_LISTING_KEYS = Object.keys(
  AGENT_TOOL_LISTING_LABEL_KEYS,
) as ReadonlyArray<AgentToolListing>;

function HostInjectionNotice({ children }: { readonly children: string }) {
  const t = useWebT();
  return (
    <div
      data-mcp-injection-notice=""
      className="flex flex-wrap items-center gap-2 px-3 py-2 text-xs leading-relaxed text-muted-foreground sm:px-4"
    >
      <StatusPill dot tone="warn" label={t("settings.skillsMcp.injectionBadge")} />
      <span>{children}</span>
    </div>
  );
}

/** #5720: what of the host's settings file was not read, said where the person looks for their servers. */
function SettingsReadIssueNotice({ issue }: { readonly issue: HostSettingsReadIssue }) {
  const t = useWebT();
  const message =
    issue.kind === "mcp_servers"
      ? t("settings.skillsMcp.readIssueMcpServers", { names: (issue.mcpServers ?? []).join(", ") })
      : issue.kind === "newer"
        ? t("settings.skillsMcp.readIssueNewer")
        : t("settings.skillsMcp.readIssueUnreadable");
  return (
    <div
      data-mcp-settings-read-issue={issue.kind}
      role="status"
      className="flex flex-wrap items-center gap-2 px-3 py-2 text-xs leading-relaxed text-muted-foreground sm:px-4"
    >
      <StatusPill dot tone="warn" label={t("settings.skillsMcp.readIssueBadge")} />
      <span>{message}</span>
    </div>
  );
}

/** The machine these sections change. A reconnect keeps it, so an open dialog and what was typed in it survive one;
 * another machine is another key, so a dialog opened for one machine never acts on the next. */
function managedMachineKey(scope: ResolvedSettingsMachineScope | undefined): string {
  // "All environments" changes servers and skills on this machine while it is online, and a dropped connection reads as
  // this machine until the fleet is known again.
  if (scope?.kind === "all") return scope.localMachine?.online ? "local" : "all";
  if (scope?.kind === "loading") return scope.pendingMachineId || "local";
  if (scope?.kind === "unavailable") return scope.missingMachineId;
  return scope && !scope.isLocal ? scope.machine?.nodeId ?? scope.label : "local";
}

function hostNotReadyText(host: HostSkillsMcpState, t: ReturnType<typeof useWebT>): string {
  if (host.status === "loading") return t("settings.skillsMcp.hostLoading");
  return host.unavailableReason ?? t("settings.skillsMcp.hostUnavailable");
}

export function SkillsMcpSettingsScreen({
  onOpenChannel,
}: {
  readonly onOpenChannel?: ((platform: string) => void) | undefined;
} = {}) {
  const host = useHostSkillsMcpSettings();
  const machineKey = managedMachineKey(useSettingsMachineScope()?.scope);
  return (
    <FallbackToastProviders>
      <SettingsPageContainer className="pt-13">
        <ConnectorsHubSection
          remoteMachineId={host.remoteTarget?.nodeId ?? null}
          targetLabel={host.targetLabel}
          isLive={host.status === "live"}
          onOpenChannel={onOpenChannel}
        />
        {host.remoteTarget ? null : <WorkspaceTransferSection />}
        <AgentToolsSection host={host} />
        <McpServersSection key={"mcp:" + machineKey} host={host} />
        <GlobalSkillsSection key={"skills:" + machineKey} host={host} />
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}

function AgentToolsSection({ host }: { readonly host: HostSkillsMcpState }) {
  const t = useWebT();
  const locale = useWebLocale();
  const isLive = host.status === "live";
  const disabledBuiltIns = new Set<string>(host.settings.disabledBuiltInSkills);
  const builtInSkills = getBuiltInSkillItems(locale);

  const toggleBuiltIn = (name: BuiltInSkillName, enabled: boolean) => {
    const next = new Set(disabledBuiltIns);
    if (enabled) next.delete(name);
    else next.add(name);
    void host.saveSettings("disabledBuiltInSkills", { disabledBuiltInSkills: [...next] });
  };

  return (
    <SettingsSection id="agent-tools" title={t("settings.skillsMcp.agentToolsTitle")}>
      {isLive && !host.externalMcpInjectionEnabled ? (
        <HostInjectionNotice>{t("settings.skillsMcp.agentToolsInjectionNote")}</HostInjectionNotice>
      ) : null}
      {!isLive ? (
        <SettingsRow
          title={t("settings.skillsMcp.agentToolsTitle")}
          description={hostNotReadyText(host, t)}
        />
      ) : (
        <>
          <SettingsRow
            title={t("settings.skillsMcp.agentToolListingTitle")}
            description={t("settings.skillsMcp.agentToolListingDescription")}
            control={
              <Select
                value={host.settings.agentToolListing}
                disabled={host.saving.agentToolListing === true || host.settingsReadIssue !== null}
                onValueChange={(value) => {
                  if (value === "core" || value === "full" || value === "core_eval") {
                    void host.saveSettings("agentToolListing", {
                      agentToolListing: value as AgentToolListing,
                    });
                  }
                }}
              >
                <SelectTrigger
                  aria-label={t("settings.skillsMcp.agentToolListingTitle")}
                  className="w-44"
                >
                  <SelectValue>
                    {(value: AgentToolListing | null) =>
                      agentToolListingLabel(value ?? host.settings.agentToolListing, locale)
                    }
                  </SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
                  {AGENT_TOOL_LISTING_KEYS.map((key) => (
                    <SelectItem key={key} value={key}>
                      {agentToolListingLabel(key, locale)}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
            }
          />
          {host.errors.agentToolListing ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              <HostErrorText message={host.errors.agentToolListing} />
            </p>
          ) : null}

          <SettingsRow
            title={t("settings.skillsMcp.agentThemeTitle")}
            description={t("settings.skillsMcp.agentThemeDescription")}
            control={
              <Switch
                aria-label={t("settings.skillsMcp.agentThemeTitle")}
                checked={host.settings.enableAgentThemeWrites}
                disabled={host.saving.enableAgentThemeWrites === true || host.settingsReadIssue !== null}
                onCheckedChange={(checked) =>
                  void host.saveSettings("enableAgentThemeWrites", {
                    enableAgentThemeWrites: Boolean(checked),
                  })
                }
              />
            }
          />
          {host.errors.enableAgentThemeWrites ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              <HostErrorText message={host.errors.enableAgentThemeWrites} />
            </p>
          ) : null}

          {builtInSkills.map((skill) => (
            <SettingsRow
              key={skill.name}
              title={skill.label}
              description={skill.description}
              control={
                <Switch
                  aria-label={t("settings.skillsMcp.enableItemAria", { name: skill.label })}
                  checked={!disabledBuiltIns.has(skill.name)}
                  disabled={host.saving.disabledBuiltInSkills === true || host.settingsReadIssue !== null}
                  onCheckedChange={(checked) => toggleBuiltIn(skill.name, Boolean(checked))}
                />
              }
            />
          ))}
          {host.errors.disabledBuiltInSkills ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              <HostErrorText message={host.errors.disabledBuiltInSkills} />
            </p>
          ) : null}
        </>
      )}
    </SettingsSection>
  );
}

function McpServersSection({ host }: { readonly host: HostSkillsMcpState }) {
  const t = useWebT();
  const locale = useWebLocale();
  const isLive = host.status === "live";
  const servers = host.settings.mcpServers;
  const serverEntries = Object.entries(servers);
  // A host from before these lists existed sends settings without them.
  const eagerServers: readonly string[] = host.settings.mcpEagerServers ?? [];
  const lazyStartServers: readonly string[] = host.settings.mcpLazyStartServers ?? [];
  // #5720: while the host has not read its settings file whole it refuses every change, so none is offered.
  const readIssue = host.settingsReadIssue !== null;

  const [editing, setEditing] = useState<{ readonly name?: string } | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [expandedServers, setExpandedServers] = useState<ReadonlySet<string>>(() => new Set());
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Only a list the host read whole can say a server is gone (own names only: "constructor" is a valid server name).
  const isGone = (name: string) => isLive && !readIssue && !Object.hasOwn(servers, name);
  if (removing !== null && !pending && isGone(removing)) setRemoving(null);

  const toggleServerDetails = (name: string) => {
    setExpandedServers((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  const saveServer = async (name: string, input: McpServerInput): Promise<boolean> => {
    if (!isLive || pending) return false;
    setPending(true);
    setError(null);
    const outcome = await host.upsertMcpServer(name, input);
    setPending(false);
    if (!outcome.ok) {
      setError(outcome.error);
      return false;
    }
    return true;
  };

  const deleteServer = async (name: string): Promise<boolean> => {
    if (!isLive || pending) return false;
    setPending(true);
    setError(null);
    const outcome = await host.removeMcpServer(name);
    setPending(false);
    if (!outcome.ok) {
      setError(outcome.error);
      return false;
    }
    return true;
  };

  const formatSecretCount = (transport: McpServerConfig["transport"], count: number): string => {
    if (count <= 0) return "";
    if (transport === "stdio") {
      return count === 1
        ? t("settings.skillsMcp.secretCountEnvOne")
        : t("settings.skillsMcp.secretCountEnvMany", { count });
    }
    return count === 1
      ? t("settings.skillsMcp.secretCountHeaderOne")
      : t("settings.skillsMcp.secretCountHeaderMany", { count });
  };

  return (
    <SettingsSection id="mcp-servers" title={t("settings.skillsMcp.mcpTitle")}>
      {host.isRemoteScope && !host.remoteTarget ? (
        <SettingsRow
          title={t("settings.skillsMcp.mcpTitle")}
          description={t("settings.skillsMcp.remoteServers", { host: host.targetLabel })}
          data-mcp-remote-only=""
        />
      ) : (
        <>
          {isLive && !host.externalMcpInjectionEnabled ? (
            <HostInjectionNotice>{t("settings.skillsMcp.mcpInjectionNote")}</HostInjectionNotice>
          ) : null}
          {!isLive ? (
            <SettingsRow
              title={t("settings.skillsMcp.mcpTitle")}
              description={hostNotReadyText(host, t)}
            />
          ) : (
        <>
          <SettingsRow
            title={t("settings.skillsMcp.manageServersTitle")}
            description={t("settings.skillsMcp.manageServersDescription")}
            control={
              host.remoteTarget && !host.remoteMcpEdit ? undefined : (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={pending || readIssue}
                  onClick={() => {
                    setError(null);
                    setEditing({});
                  }}
                >
                  {t("settings.skillsMcp.addServer")}
                </Button>
              )
            }
          />
          {host.settingsReadIssue ? <SettingsReadIssueNotice issue={host.settingsReadIssue} /> : null}
          {serverEntries.length === 0 && !host.settingsReadIssue ? (
            <SettingsRow
              title={t("settings.skillsMcp.emptyServersTitle")}
              description={t("settings.skillsMcp.emptyServersDescription")}
            />
          ) : null}
          {serverEntries.map(([name, server]) => {
            const secretCount = Object.keys(
              server.transport === "stdio" ? server.env : server.headers,
            ).length;
            const secretSummary = formatSecretCount(server.transport, secretCount);
            const sdkBadges = supportedSdkBadges(server.transport, locale);
            const isExpanded = expandedServers.has(name);
            return (
              <Fragment key={name}>
                <SettingsRow
                  title={name}
                  description={
                    <span className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs">
                      <span>{server.transport === "stdio" ? t("settings.skillsMcp.dialog.transportStdio") : t("settings.skillsMcp.dialog.transportHttp")}</span>
                      {secretSummary ? <><span aria-hidden="true">·</span><span>{secretSummary}</span></> : null}
                      <span aria-hidden="true">·</span>
                      <span>{t("settings.skillsMcp.agentsSeeAs", { providerName: goatMcpProviderName(name) })}</span>
                    </span>
                  }
                  control={
                    <div className="flex items-center gap-1.5">
                      <Switch
                        aria-label={t("settings.skillsMcp.enableItemAria", { name })}
                        checked={server.enabled}
                        disabled={pending || readIssue}
                        onCheckedChange={(enabled) => void saveServer(name, toggleConfigToInput(server, Boolean(enabled)))}
                      />
                      <Button size="xs" variant="ghost" data-mcp-server-details-toggle={name} aria-expanded={isExpanded} onClick={() => toggleServerDetails(name)}>
                        {isExpanded ? t("codexHooks.modal.hideDetails") : t("settings.machines.details")}
                      </Button>
                      <Button size="xs" variant="ghost" disabled={pending || readIssue} onClick={() => { setError(null); setEditing({ name }); }}>
                        {t("settings.skillsMcp.action.edit")}
                      </Button>
                      <Button size="xs" variant="ghost" disabled={pending || readIssue} onClick={() => { setError(null); setRemoving(name); }}>
                        {t("settings.skillsMcp.action.remove")}
                      </Button>
                    </div>
                  }
                >
                  {isExpanded ? (
                    <div data-mcp-server-details={name} className="mt-2 mb-2 space-y-2 rounded-lg bg-muted/40 px-3 py-2.5 text-xs text-muted-foreground">
                      <div className="font-mono text-xs text-foreground">
                        <CardPreview text={server.transport === "stdio" ? server.command : safeUrlOrigin(server.url)} />
                      </div>
                      <div data-mcp-sdk-badges={server.transport} aria-label={t("settings.skillsMcp.sdkSupportLabel")} className="flex flex-wrap items-center gap-1.5">
                        <span className="text-xs font-medium text-muted-foreground">{t("settings.skillsMcp.sdkSupportLabel")}:</span>
                        {sdkBadges.map((badge) => (
                          <span key={badge.id} data-mcp-sdk-badge={badge.id} className="rounded-md bg-muted px-1.5 py-0.5 text-xs text-muted-foreground">{badge.label}</span>
                        ))}
                      </div>
                    </div>
                  ) : null}
                </SettingsRow>
                {server.transport === "stdio" ? (
                  <SettingsRow
                    title={t("settings.skillsMcp.lazyStartTitle")}
                    description={t("settings.skillsMcp.lazyStartDescription")}
                    control={
                      <Switch
                        aria-label={`${t("settings.skillsMcp.lazyStartTitle")} — ${name}`}
                        checked={!eagerServers.includes(name)}
                        disabled={!isLive || readIssue || host.saving.mcpEagerServers === true}
                        onCheckedChange={(checked) => {
                          // On: not eager, and opted in too, so it is on demand even on a host started with
                          // GOAT2_MCP_LAZY_DEFAULT=0. Off: eager, which wins over the opt-in list.
                          const eager = eagerServers.filter((item) => item !== name);
                          const lazy = lazyStartServers.filter((item) => item !== name);
                          void host.saveSettings("mcpEagerServers", {
                            mcpEagerServers: checked ? eager : [...eager, name],
                            mcpLazyStartServers: checked ? [...lazy, name] : lazy,
                          });
                        }}
                      />
                    }
                  />
                ) : (
                  <McpOAuthRow server={name} url={server.url} machine={host.remoteTarget} />
                )}
              </Fragment>
            );
          })}
          {host.errors.mcpEagerServers ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              <HostErrorText message={host.errors.mcpEagerServers} />
            </p>
          ) : null}
          {error && editing === null && removing === null ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              <HostErrorText message={error} />
            </p>
          ) : null}

          <AlertDialog
            open={removing !== null}
            onOpenChange={(open) => {
              if (!open && !pending) {
                setError(null);
                setRemoving(null);
              }
            }}
          >
            <AlertDialogPopup>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  {t("settings.skillsMcp.removeServerTitle", { name: removing ?? "" })}
                </AlertDialogTitle>
                <AlertDialogDescription>
                  {t("settings.skillsMcp.removeServerDescription")}
                </AlertDialogDescription>
              </AlertDialogHeader>
              {error ? (
                <p role="alert" className="px-6 pb-2 text-sm text-destructive">
                  <HostErrorText message={error} />
                </p>
              ) : null}
              <AlertDialogFooter>
                <AlertDialogClose render={<Button variant="outline" />}>
                  {t("settings.skillsMcp.action.cancel")}
                </AlertDialogClose>
                <Button
                  variant="destructive"
                  disabled={pending}
                  onClick={() => {
                    const target = removing;
                    if (target) {
                      void deleteServer(target).then((ok) => {
                        if (ok) setRemoving(null);
                      });
                    }
                  }}
                >
                  {t("settings.skillsMcp.action.remove")}
                </Button>
              </AlertDialogFooter>
            </AlertDialogPopup>
          </AlertDialog>
        </>
      )}
        </>
      )}
      {editing !== null ? (
        <McpServerDialog
          key={editing.name ?? "__new__"}
          originalName={editing.name}
          initialConfig={editing.name ? servers[editing.name] : undefined}
          existingNames={new Set(Object.keys(servers))}
          secretsStayOn={host.remoteTarget && !host.remoteMcpEdit ? host.targetLabel : undefined}
          savesOn={host.remoteTarget && host.remoteMcpEdit ? host.targetLabel : undefined}
          pending={pending}
          removedElsewhere={editing.name !== undefined && !pending && isGone(editing.name)}
          notReady={isLive ? null : hostNotReadyText(host, t)}
          serverError={error}
          onClose={() => {
            if (!pending) {
              setError(null);
              setEditing(null);
            }
          }}
          onSave={async (name, input) => {
            const ok = await saveServer(name, input);
            if (ok) setEditing(null);
          }}
        />
      ) : null}
    </SettingsSection>
  );
}

function McpServerDialog({
  originalName,
  initialConfig,
  existingNames,
  secretsStayOn: secretsStayOnNow,
  savesOn: savesOnNow,
  pending,
  removedElsewhere,
  notReady,
  serverError,
  onClose,
  onSave,
}: {
  readonly originalName?: string | undefined;
  readonly initialConfig?: McpServerConfig | undefined;
  readonly existingNames: ReadonlySet<string>;
  /** Another machine's label: its command, arguments, URL and secret values are entered there (they never cross
   * Pen 2); here a server is turned on or off and stored keys are kept or dropped. */
  readonly secretsStayOn?: string | undefined;
  /** Another machine that stores what is typed here: the values go there once and stay only there. */
  readonly savesOn?: string | undefined;
  readonly pending: boolean;
  /** The server being edited is no longer on the host: saving would quietly create it again. */
  readonly removedElsewhere: boolean;
  /** Why the host cannot take a save now (a dropped connection); what was typed stays. */
  readonly notReady: string | null;
  readonly serverError: string | null;
  readonly onClose: () => void;
  readonly onSave: (name: string, input: McpServerInput) => Promise<void>;
}) {
  const imeForm = useImeSafeFormProps();
  const t = useWebT();
  const locale = useWebLocale();
  const [draft, setDraft] = useState<McpDraft>(() => draftFor(originalName ?? "", initialConfig));
  // Each transport keeps its own keys: a stored environment secret is never sent as a header, nor the reverse.
  const [entriesByTransport, setEntriesByTransport] = useState(() => ({ stdio: [], http: [], [draft.transport]: draft.entries } as Record<McpDraft["transport"], McpDraft["entries"]>));
  const entries = entriesByTransport[draft.transport];
  // Read once: a dropped connection forgets the target's abilities until it is back.
  const [secretsStayOn] = useState(secretsStayOnNow);
  const [savesOn] = useState(savesOnNow);
  // Another machine: its command, arguments, URL and secret values are entered there (they can hold credentials).
  const ownMachineOnly = secretsStayOn !== undefined;
  const [error, setError] = useState<string | null>(null);
  const [opened] = useState(() => JSON.stringify([draft, entriesByTransport]));

  // What is entered here can hold credentials, so it is kept nowhere else: closing by Escape or a click outside asks.
  const leave = async () => {
    if (pending) return;
    if (!removedElsewhere && JSON.stringify([draft, entriesByTransport]) !== opened && !(await confirmWithDialogFallback(t("settings.skillsMcp.dialog.discardConfirm"), {
      variant: "destructive",
      initialFocus: "cancel",
      labels: { confirm: t("settings.skillsMcp.dialog.discard"), cancel: t("settings.skillsMcp.dialog.keepEditing") },
    }))) return;
    onClose();
  };

  const change = (patch: Partial<McpDraft>) => {
    setError(null);
    setDraft((prev) => ({ ...prev, ...patch }));
  };
  const changeEntries = (next: McpDraft["entries"]) => {
    setError(null);
    setEntriesByTransport((prev) => ({ ...prev, [draft.transport]: next }));
  };

  const handleSubmit = (event: React.FormEvent) => {
    event.preventDefault();
    if (removedElsewhere || notReady !== null) return;
    const parsed = inputFromDraft({ ...draft, entries }, existingNames, originalName, locale);
    if ("error" in parsed) {
      setError(parsed.error);
      return;
    }
    void onSave(parsed.name, parsed.server);
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) void leave();
      }}
    >
      <DialogPopup>
        <DialogHeader>
          <DialogTitle>
            {originalName
              ? t("settings.skillsMcp.dialog.editTitle", { name: originalName })
              : t("settings.skillsMcp.dialog.addTitle")}
          </DialogTitle>
          <DialogDescription>{t("settings.skillsMcp.dialog.description")}</DialogDescription>
          {savesOn ? (
            <p className="text-xs text-muted-foreground" data-mcp-saves-on="">
              {t("settings.skillsMcp.dialog.remoteSavesOnNote", { host: savesOn })}
            </p>
          ) : null}
        </DialogHeader>
        <DialogPanel>
          <form {...imeForm} id="mcp-server-form" className="grid gap-4" onSubmit={handleSubmit}>
            <div className="grid gap-1">
              <Label htmlFor="mcp-name">{t("settings.skillsMcp.dialog.nameLabel")}</Label>
              <Input
                id="mcp-name"
                disabled={Boolean(originalName)}
                placeholder="linear"
                value={draft.name}
                onChange={(event) => change({ name: event.target.value })}
              />
            </div>

            <fieldset className="grid gap-1">
              <legend className="text-sm font-medium">
                {t("settings.skillsMcp.dialog.transportLabel")}
              </legend>
              <div className="flex gap-4 text-sm">
                <label className="flex items-center gap-1.5">
                  <input
                    type="radio"
                    name="mcp-transport"
                    className="accent-[var(--fg-primary)]"
                    checked={draft.transport === "stdio"}
                    disabled={ownMachineOnly}
                    onChange={() => change({ transport: "stdio" })}
                  />
                  {t("settings.skillsMcp.dialog.transportStdio")}
                </label>
                <label className="flex items-center gap-1.5">
                  <input
                    type="radio"
                    name="mcp-transport"
                    className="accent-[var(--fg-primary)]"
                    checked={draft.transport === "http"}
                    disabled={ownMachineOnly}
                    onChange={() => change({ transport: "http" })}
                  />
                  {t("settings.skillsMcp.dialog.transportHttp")}
                </label>
              </div>
            </fieldset>

            {draft.transport === "stdio" ? (
              <>
                <div className="grid gap-1">
                  <Label htmlFor="mcp-command">{t("settings.skillsMcp.dialog.commandLabel")}</Label>
                  <Input
                    id="mcp-command"
                    placeholder="npx"
                    disabled={ownMachineOnly}
                    value={draft.command}
                    onChange={(event) => change({ command: event.target.value })}
                  />
                </div>
                <div className="grid gap-1">
                  <Label htmlFor="mcp-args">{t("settings.skillsMcp.dialog.argsLabel")}</Label>
                  <Textarea
                    id="mcp-args"
                    placeholder={"-y\n@modelcontextprotocol/server-filesystem"}
                    disabled={ownMachineOnly}
                    value={draft.args}
                    onChange={(event) => change({ args: event.target.value })}
                  />
                </div>
              </>
            ) : (
              <div className="grid gap-1">
                <Label htmlFor="mcp-url">{t("settings.skillsMcp.dialog.urlLabel")}</Label>
                <Input
                  id="mcp-url"
                  placeholder="https://mcp.example.com/sse"
                  disabled={ownMachineOnly}
                  value={draft.url}
                  onChange={(event) => change({ url: event.target.value })}
                />
                <p className="text-xs text-muted-foreground">
                  {t("settings.skillsMcp.dialog.urlHint")}
                </p>
              </div>
            )}

            <fieldset className="grid gap-2">
              <legend className="text-sm font-medium">
                {draft.transport === "stdio"
                  ? t("settings.skillsMcp.dialog.envVarsLabel")
                  : t("settings.skillsMcp.dialog.headersLabel")}
              </legend>
              {entries.map((entry, index) => (
                <div key={entry.id} className="flex gap-2">
                  <Input
                    aria-label={t("settings.skillsMcp.dialog.keyAria", { index: index + 1 })}
                    placeholder={draft.transport === "stdio" ? "API_KEY" : "Authorization"}
                    disabled={entry.existing && entry.value === SECRET_REDACTED}
                    value={entry.key}
                    onChange={(event) =>
                      changeEntries(entries.map((row, i) => (i === index ? { ...row, key: event.target.value } : row)))
                    }
                  />
                  <Input
                    aria-label={t("settings.skillsMcp.dialog.valueAria", { index: index + 1 })}
                    type="password"
                    placeholder={t("settings.skillsMcp.dialog.secretPlaceholder")}
                    disabled={ownMachineOnly}
                    value={entry.value}
                    onChange={(event) =>
                      changeEntries(entries.map((row, i) => (i === index ? { ...row, value: event.target.value } : row)))
                    }
                  />
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => changeEntries(entries.filter((_, i) => i !== index))}
                  >
                    {t("settings.skillsMcp.action.remove")}
                  </Button>
                </div>
              ))}
              {ownMachineOnly ? (
                <p className="text-xs text-muted-foreground" data-mcp-secrets-stay-on="">
                  {t("settings.skillsMcp.dialog.remoteSecretsNote", { host: secretsStayOn })}
                </p>
              ) : (
                <div>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => changeEntries([...entries, { id: randomUUID(), key: "", value: "", existing: false }])}
                  >
                    {t("settings.skillsMcp.action.addKey")}
                  </Button>
                </div>
              )}
            </fieldset>

            {removedElsewhere || notReady !== null ? (
              <p role="alert" data-mcp-dialog-blocked={removedElsewhere ? "removed" : "not-ready"} className="text-sm text-destructive">
                {removedElsewhere ? t("settings.skillsMcp.dialog.removedElsewhere") : notReady}
              </p>
            ) : error || serverError ? (
              <p role="alert" className="text-sm text-destructive">
                {error ? <HostErrorText message={error} /> : serverError ? <HostErrorText message={serverError} /> : null}
              </p>
            ) : null}
          </form>
        </DialogPanel>
        <DialogFooter>
          <Button variant="outline" onClick={onClose} disabled={pending}>
            {removedElsewhere ? t("settings.skillsMcp.action.close") : t("settings.skillsMcp.action.cancel")}
          </Button>
          <Button type="submit" form="mcp-server-form" disabled={pending || removedElsewhere || notReady !== null}>
            {t("settings.skillsMcp.action.save")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

function GlobalSkillsSection({ host }: { readonly host: HostSkillsMcpState }) {
  const t = useWebT();
  const isLive = host.status === "live";
  const [removing, setRemoving] = useState<GlobalSkillEntry | null>(null);
  const folder = host.skillsInventory?.globalSkillsDir ?? null;
  const { copied, failed: copyFailed, copy: copyFolder } = useCopyStatus(folder);
  // Settings › Global skills manages `<dataDir>/skills` (`goat:<folder>`) entries that can be
  // toggled and removed here; user-global/workspace skills appear in the composer `$` picker.
  const skills = (host.skillsInventory?.skills ?? []).filter(
    (skill) => skill.source === undefined || skill.source === "goat",
  );
  const disabledSet = new Set(host.settings.disabledGlobalSkills);
  const busy = host.skillsLoading || host.saving.disabledGlobalSkills === true;

  // Removed elsewhere while the question was open: there is nothing left to confirm.
  if (removing !== null && isLive && !busy && host.skillsInventory && !skills.some((skill) => skill.name === removing.name)) setRemoving(null);

  const setSkillEnabled = (name: string, enabled: boolean) => {
    const next = new Set(disabledSet);
    if (enabled) next.delete(name);
    else next.add(name);
    void host.saveSettings("disabledGlobalSkills", { disabledGlobalSkills: [...next] });
  };

  return (
    <SettingsSection id="global-skills" title={t("settings.skillsMcp.globalSkillsTitle")}>
      {host.isRemoteScope && !host.remoteTarget ? (
        <SettingsRow
          title={t("settings.skillsMcp.globalSkillsTitle")}
          description={t("settings.skillsMcp.remoteSkills", { host: host.targetLabel })}
          data-global-skills-remote-only=""
        />
      ) : !isLive ? (
        <SettingsRow
          title={t("settings.skillsMcp.globalSkillsTitle")}
          description={hostNotReadyText(host, t)}
        />
      ) : (
        <>
          <SettingsRow
            title={t("settings.skillsMcp.skillsFolderTitle")}
            description={
              <span className="flex min-w-0 flex-col gap-0.5">
                <span>
                  {t("settings.skillsMcp.skillsFolderPrefix")} <code>$goat:&lt;folder-name&gt;</code>.
                </span>
                {folder ? (
                  <HintTooltip label={folder}>
                    <code className="block min-w-0 truncate font-mono text-xs text-muted-foreground">{folder}</code>
                  </HintTooltip>
                ) : (
                  <span>{t("settings.skillsMcp.skillsFolderRescanHint")}</span>
                )}
              </span>
            }
            control={
              <div className="flex items-center gap-2">
                <Button size="sm" variant="outline" disabled={!folder} onClick={copyFolder}>
                  {copied ? t("settings.skillsMcp.copied") : t("settings.skillsMcp.copyPath")}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => void host.rescanGlobalSkills()}
                >
                  {t("settings.skillsMcp.rescan")}
                </Button>
              </div>
            }
          />
          {copyFailed ? (
            <p role="alert" data-skills-folder-copy-failed="" className="px-4 py-1 text-sm text-destructive">
              {t("settings.skillsMcp.copyFailed")}
            </p>
          ) : null}
          {skills.length === 0 ? (
            <SettingsRow
              title={t("settings.skillsMcp.emptySkillsTitle")}
              description={t("settings.skillsMcp.emptySkillsDescription")}
            />
          ) : null}
          {skills.map((skill) => (
            <SettingsRow
              key={skill.name}
              title={skill.displayName ? `${skill.displayName} (${skill.name})` : skill.name}
              description={<CardPreview text={skill.description ?? skill.path} />}
              control={
                <div className="flex items-center gap-2">
                  <Switch
                    aria-label={t("settings.skillsMcp.enableItemAria", { name: skill.name })}
                    checked={!disabledSet.has(skill.name)}
                    disabled={busy || host.settingsReadIssue !== null}
                    onCheckedChange={(enabled) => setSkillEnabled(skill.name, Boolean(enabled))}
                  />
                  <Button
                    size="xs"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => setRemoving(skill)}
                  >
                    {t("settings.skillsMcp.action.remove")}
                  </Button>
                </div>
              }
            />
          ))}
          {host.skillsError || host.errors.disabledGlobalSkills ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              <HostErrorText message={host.skillsError || host.errors.disabledGlobalSkills || ""} />
            </p>
          ) : null}

          <AlertDialog
            open={removing !== null}
            onOpenChange={(open) => {
              if (!open && !host.skillsLoading) setRemoving(null);
            }}
          >
            <AlertDialogPopup>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  {t("settings.skillsMcp.removeSkillTitle", { name: removing?.name ?? "" })}
                </AlertDialogTitle>
                <AlertDialogDescription>
                  {t("settings.skillsMcp.removeSkillDescription")}
                </AlertDialogDescription>
              </AlertDialogHeader>
              {host.skillsError ? (
                <p role="alert" className="px-6 pb-2 text-sm text-destructive">
                  <HostErrorText message={host.skillsError} />
                </p>
              ) : null}
              <AlertDialogFooter>
                <AlertDialogClose render={<Button variant="outline" />}>
                  {t("settings.skillsMcp.action.cancel")}
                </AlertDialogClose>
                <Button
                  variant="destructive"
                  disabled={host.skillsLoading}
                  onClick={() => {
                    const target = removing;
                    if (target) {
                      void host.removeGlobalSkill(target.name).then((outcome) => {
                        if (outcome.ok) setRemoving(null);
                      });
                    }
                  }}
                >
                  {t("settings.skillsMcp.action.remove")}
                </Button>
              </AlertDialogFooter>
            </AlertDialogPopup>
          </AlertDialog>
        </>
      )}
    </SettingsSection>
  );
}
