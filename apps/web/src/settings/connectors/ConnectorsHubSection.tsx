// Unified Personal Connectors Hub embedded in Settings -> Skills & MCP (/settings/skills-mcp,
// permanent alias /settings/connectors).
// Strictly zero useEffect, zero manual memo hooks, zero raw hex, monochrome ink primary CTAs,
// IME-safe forms, and Light/Dark semantic token parity.
import type {
  ConnectorAuthMode,
  ConnectorHealthStatus,
  ConnectorManifestRecord,
  ConnectorOnboardingState,
  StarterCatalogEntry,
} from "@goat2/contracts-rs";
import { useState, type FormEvent, type ReactNode } from "react";
import { SettingsRow, SettingsSection } from "../../components/settings/settingsLayout.tsx";
import { Badge } from "../../components/ui/badge.tsx";
import { Button } from "../../components/ui/button.tsx";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../../components/ui/dialog.tsx";
import { Input } from "../../components/ui/input.tsx";
import { Label } from "../../components/ui/label.tsx";
import { Switch } from "../../components/ui/switch.tsx";
import { Textarea } from "../../components/ui/textarea.tsx";
import { useWebT } from "../../i18n/index.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import { ConnectorApprovalCard } from "./ConnectorApprovalCard.tsx";
import { ConnectorBrandChip } from "./ConnectorBrandChip.tsx";
import {
  decideConnectorApproval,
  installCatalogConnector,
  refreshConnectors,
  restartConnector,
  revokeConnectorOAuth,
  revokeStandingGrant,
  saveConnectorVaultSecret,
  startConnectorOAuthLogin,
  uninstallConnector,
  updateConnector,
  useConnectorsSnapshot,
} from "./connectorsStore.ts";

type HubFilter = "all" | "mcp" | "channels";

interface ConnectorsHubSectionProps {
  readonly remoteMachineId: string | null;
  readonly targetLabel: string;
  readonly isLive: boolean;
  readonly onOpenChannel?: ((platform: string) => void) | undefined;
}

function PlugIcon() {
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M12 22v-5" />
      <path d="M9 8V2" />
      <path d="M15 8V2" />
      <path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z" />
    </svg>
  );
}

function PlusIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M5 12h14" />
      <path d="M12 5v14" />
    </svg>
  );
}

function authModeLabelKey(mode: ConnectorAuthMode) {
  switch (mode) {
    case "oauth_dcr":
      return "settings.connectors.authMode.oauthDcr" as const;
    case "oauth_cimd_or_byo":
      return "settings.connectors.authMode.oauthCimdOrByo" as const;
    case "oauth_byo_client_id":
      return "settings.connectors.authMode.oauthByoClientId" as const;
    case "local_stdio":
      return "settings.connectors.authMode.localStdio" as const;
    case "first_party_channel":
      return "settings.connectors.authMode.firstPartyChannel" as const;
    case "phase2_declarative":
      return "settings.connectors.authMode.phase2Declarative" as const;
  }
}

function statusBadgeVariant(
  state: ConnectorOnboardingState,
  health: ConnectorHealthStatus,
): "default" | "outline" | "warning" | "error" {
  if (health === "refused" || state === "failed") return "error";
  if (
    state === "pending_approval" ||
    state === "needs_auth" ||
    state === "needs_reconsent" ||
    state === "expired" ||
    health === "needs_auth" ||
    health === "degraded" ||
    health === "needs_reconsent"
  ) {
    return "warning";
  }
  if (state === "connected" && health === "healthy") return "default";
  return "outline";
}

function statusLabelKey(state: ConnectorOnboardingState, health: ConnectorHealthStatus) {
  if (state === "pending_approval") return "settings.connectors.status.pendingApproval" as const;
  if (state === "needs_reconsent" || health === "needs_reconsent") {
    return "settings.connectors.status.needsReconsent" as const;
  }
  if (state === "needs_auth" || health === "needs_auth") {
    return "settings.connectors.status.needsAuth" as const;
  }
  if (state === "connected" && health === "healthy") {
    return "settings.connectors.status.connected" as const;
  }
  if (health === "refused") return "settings.connectors.status.refused" as const;
  if (health === "unreachable") return "settings.connectors.status.unreachable" as const;
  if (health === "degraded") return "settings.connectors.status.degraded" as const;
  if (state === "disabled" || health === "stopped") {
    return "settings.connectors.status.stopped" as const;
  }
  return "settings.connectors.status.installing" as const;
}

function InstalledConnectorCard({
  connector,
  remoteMachineId,
  readOnlyRemote,
  busyKey,
}: {
  readonly connector: ConnectorManifestRecord;
  readonly remoteMachineId: string | null;
  readonly readOnlyRemote: boolean;
  readonly busyKey: string | null;
}) {
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);
  const [instructions, setInstructions] = useState(connector.customInstructions ?? "");
  const [newAccountId, setNewAccountId] = useState("");
  const [newAccountLabel, setNewAccountLabel] = useState("");
  const [secretSlot, setSecretSlot] = useState("oauth_client_id");
  const [secretValue, setSecretValue] = useState("");
  const [secretSavedNotice, setSecretSavedNotice] = useState(false);

  const busy = busyKey !== null;
  const locked = busy || readOnlyRemote;
  const isPendingApproval = connector.onboardingState === "pending_approval";
  const oauthSupported = connector.spec.tierKind === "mcp" && connector.spec.oauth_supported;
  const draftToSendRequired =
    connector.spec.tierKind === "mcp" && connector.spec.requires_draft_to_send_approval;

  const handleSaveInstructions = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (readOnlyRemote) return;
    void updateConnector(remoteMachineId, {
      connectorId: connector.id,
      customInstructions: instructions,
    });
  };
  const instructionsFormProps = useImeSafeFormProps();

  const handleAddAccount = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (readOnlyRemote) return;
    const id = newAccountId.trim().toLowerCase();
    const label = newAccountLabel.trim() || id;
    if (!id) return;
    void updateConnector(remoteMachineId, {
      connectorId: connector.id,
      accountAction: { action: "add_or_rename", accountId: id, label },
    }).then((res) => {
      if (res.ok) {
        setNewAccountId("");
        setNewAccountLabel("");
      }
    });
  };
  const accountFormProps = useImeSafeFormProps();

  const handleSaveSecret = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (readOnlyRemote) return;
    const trimmed = secretValue.trim();
    if (!trimmed) return;
    void saveConnectorVaultSecret(remoteMachineId, connector.id, secretSlot.trim(), trimmed).then(
      (res) => {
        if (res.ok) {
          setSecretValue("");
          setSecretSavedNotice(true);
        }
      },
    );
  };
  const secretFormProps = useImeSafeFormProps();

  const placementLabel =
    connector.placement.kind === "machine_bound"
      ? t("settings.connectors.placement.machineBound", { machine: connector.placement.machineId })
      : connector.placement.kind === "local_host"
        ? t("settings.connectors.placement.localHost")
        : t("settings.connectors.placement.remoteUrl");

  return (
    <div
      data-connector-card={connector.id}
      className="flex flex-col gap-3 border-t border-border/60 px-3 py-3 first:border-t-0 sm:px-4"
    >
      <div className="flex flex-col gap-2">
        <div className="flex min-w-0 items-center justify-between gap-2">
          <div className="flex min-w-0 flex-1 items-center gap-2.5">
            <ConnectorBrandChip
              connectorId={connector.id}
              presetId={connector.catalogPresetId}
              size="md"
            />
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
              <span className="max-w-[200px] truncate text-sm font-medium text-foreground">
                {connector.displayName}
              </span>
              <Badge
                variant={statusBadgeVariant(connector.onboardingState, connector.health)}
                className="h-5 max-w-[132px] shrink-0 overflow-hidden whitespace-nowrap"
              >
                <span className="truncate">
                  {t(statusLabelKey(connector.onboardingState, connector.health))}
                </span>
              </Badge>
              <Badge
                variant="outline"
                className="h-5 max-w-[144px] shrink-0 overflow-hidden whitespace-nowrap"
              >
                <span className="truncate">{placementLabel}</span>
              </Badge>
              {draftToSendRequired ? (
                <Badge
                  variant="warning"
                  className="h-5 max-w-[152px] shrink-0 overflow-hidden whitespace-nowrap"
                >
                  <span className="truncate">{t("settings.connectors.draftSendGuardBadge")}</span>
                </Badge>
              ) : null}
            </div>
          </div>
          <Switch
            aria-label={t("settings.connectors.toggleConnector", { name: connector.displayName })}
            checked={connector.enabled}
            disabled={locked || isPendingApproval}
            onCheckedChange={(enabled) =>
              void updateConnector(remoteMachineId, { connectorId: connector.id, enabled })
            }
          />
        </div>
        {connector.healthDetail ? (
          <p className="line-clamp-2 pl-10.5 text-xs leading-relaxed text-muted-foreground">
            {connector.healthDetail}
          </p>
        ) : null}
        <div className="flex flex-wrap items-center justify-between gap-2 pl-10.5">
          {connector.accounts.length > 0 ? (
            <div className="flex flex-wrap items-center gap-1.5" data-connector-accounts={connector.id}>
              {connector.accounts.map((acct) => (
                <div
                  key={acct.id}
                  className="inline-flex h-6 max-w-[240px] shrink-0 items-center gap-1.5 overflow-hidden rounded-full border border-border bg-muted/50 px-2.5 text-xs text-foreground"
                >
                  <span className="min-w-0 truncate">{acct.label}</span>
                  {acct.isDefault ? (
                    <span className="shrink-0 whitespace-nowrap text-muted-foreground">
                      ({t("settings.connectors.defaultAccount")})
                    </span>
                  ) : (
                    <button
                      type="button"
                      disabled={locked}
                      className="shrink-0 whitespace-nowrap text-xs underline text-muted-foreground hover:text-foreground disabled:opacity-50"
                      onClick={() =>
                        void updateConnector(remoteMachineId, {
                          connectorId: connector.id,
                          accountAction: { action: "set_default", accountId: acct.id },
                        })
                      }
                    >
                      {t("settings.connectors.setDefaultAccount")}
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={locked}
                    aria-label={t("settings.connectors.removeAccount", { label: acct.label })}
                    className="shrink-0 text-xs text-muted-foreground hover:text-foreground disabled:opacity-50"
                    onClick={() =>
                      void updateConnector(remoteMachineId, {
                        connectorId: connector.id,
                        accountAction: { action: "remove", accountId: acct.id },
                      })
                    }
                  >
                    ×
                  </button>
                </div>
              ))}
            </div>
          ) : (
            <span />
          )}
          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            {connector.onboardingState === "needs_reconsent" ? (
              <Button
                size="sm"
                variant="default"
                disabled={locked}
                data-connector-reconsent={connector.id}
                onClick={() =>
                  void updateConnector(remoteMachineId, {
                    connectorId: connector.id,
                    reconsent: true,
                    expectedSurfaceHash: connector.surfaceHash,
                  })
                }
              >
                {t("settings.connectors.approval.approveInstall")}
              </Button>
            ) : null}
            {oauthSupported ? (
              <Button
                size="sm"
                variant={connector.onboardingState === "needs_auth" ? "default" : "outline"}
                disabled={locked || isPendingApproval}
                data-connector-oauth-login={connector.id}
                onClick={() => void startConnectorOAuthLogin(remoteMachineId, connector.id)}
              >
                {connector.onboardingState === "connected"
                  ? t("settings.connectors.actionReauth")
                  : t("settings.connectors.actionSignIn")}
              </Button>
            ) : null}
            {oauthSupported && connector.onboardingState === "connected" ? (
              <Button
                size="sm"
                variant="outline"
                disabled={locked || isPendingApproval}
                data-connector-oauth-revoke={connector.id}
                onClick={() => void revokeConnectorOAuth(remoteMachineId, connector.id)}
              >
                {t("settings.connectors.actionSignOut")}
              </Button>
            ) : null}
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => setExpanded((prev) => !prev)}
            >
              {expanded
                ? t("settings.connectors.actionHideDetails")
                : t("settings.connectors.actionManage")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={locked || !connector.enabled || isPendingApproval}
              onClick={() => void restartConnector(remoteMachineId, connector.id)}
            >
              {t("settings.connectors.actionRestart")}
            </Button>
          </div>
        </div>
      </div>

      {expanded ? (
        <div className="flex flex-col gap-4 rounded-lg border border-border/70 bg-muted/30 p-3">
          <form onSubmit={handleSaveInstructions} {...instructionsFormProps} className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2">
              <Label htmlFor={`conn-inst-${connector.id}`} className="text-xs font-medium">
                {t("settings.connectors.customInstructionsLabel")}
              </Label>
              <span className="text-xs text-muted-foreground">{instructions.length} / 4096</span>
            </div>
            <Textarea
              id={`conn-inst-${connector.id}`}
              rows={3}
              maxLength={4096}
              disabled={locked}
              value={instructions}
              onChange={(e) => setInstructions(e.target.value)}
              placeholder={t("settings.connectors.customInstructionsPlaceholder")}
              className="text-xs"
            />
            <div className="flex justify-end">
              <Button type="submit" size="sm" variant="outline" disabled={locked}>
                {t("settings.connectors.saveInstructions")}
              </Button>
            </div>
          </form>

          <form onSubmit={handleAddAccount} {...accountFormProps} className="flex flex-wrap items-end gap-2">
            <div className="flex min-w-32 flex-1 flex-col gap-1">
              <Label htmlFor={`conn-acct-id-${connector.id}`} className="text-xs">
                {t("settings.connectors.accountIdLabel")}
              </Label>
              <Input
                id={`conn-acct-id-${connector.id}`}
                value={newAccountId}
                disabled={readOnlyRemote}
                onChange={(e) => setNewAccountId(e.target.value)}
                placeholder={t("settings.connectors.accountIdPlaceholder")}
                className="h-8 text-xs"
              />
            </div>
            <div className="flex min-w-36 flex-1 flex-col gap-1">
              <Label htmlFor={`conn-acct-label-${connector.id}`} className="text-xs">
                {t("settings.connectors.accountLabelField")}
              </Label>
              <Input
                id={`conn-acct-label-${connector.id}`}
                value={newAccountLabel}
                disabled={readOnlyRemote}
                onChange={(e) => setNewAccountLabel(e.target.value)}
                placeholder={t("settings.connectors.accountLabelPlaceholder")}
                className="h-8 text-xs"
              />
            </div>
            <Button type="submit" size="sm" variant="outline" disabled={locked}>
              {t("settings.connectors.addAccount")}
            </Button>
          </form>

          <form onSubmit={handleSaveSecret} {...secretFormProps} className="flex flex-wrap items-end gap-2">
            <div className="flex min-w-32 flex-1 flex-col gap-1">
              <Label htmlFor={`conn-sec-slot-${connector.id}`} className="text-xs">
                {t("settings.connectors.vaultSlotLabel")}
              </Label>
              <Input
                id={`conn-sec-slot-${connector.id}`}
                value={secretSlot}
                disabled={readOnlyRemote}
                onChange={(e) => setSecretSlot(e.target.value)}
                className="h-8 font-mono text-xs"
              />
            </div>
            <div className="flex min-w-44 flex-1 flex-col gap-1">
              <Label htmlFor={`conn-sec-val-${connector.id}`} className="text-xs">
                {t("settings.connectors.vaultValueLabel")}
              </Label>
              <Input
                id={`conn-sec-val-${connector.id}`}
                type="password"
                autoComplete="off"
                value={secretValue}
                disabled={readOnlyRemote}
                onChange={(e) => {
                  setSecretValue(e.target.value);
                  setSecretSavedNotice(false);
                }}
                placeholder={t("settings.connectors.vaultWriteOnlyPlaceholder")}
                className="h-8 text-xs"
              />
            </div>
            <Button type="submit" size="sm" variant="outline" disabled={locked || !secretValue.trim()}>
              {t("settings.connectors.saveSecret")}
            </Button>
            {secretSavedNotice ? (
              <span className="text-xs text-muted-foreground" role="status">
                {t("settings.connectors.secretStoredWriteOnly")}
              </span>
            ) : null}
          </form>

          <div className="flex justify-end border-t border-border/50 pt-2">
            <Button
              size="sm"
              variant="outline"
              disabled={locked}
              onClick={() => void uninstallConnector(remoteMachineId, connector.id)}
            >
              {t("settings.connectors.actionUninstall")}
            </Button>
          </div>
        </div>
      ) : null}
    </div>
  );
}

function StarterCatalogDialog({
  open,
  onOpenChange,
  catalog,
  installedIds,
  remoteMachineId,
  busyKey,
  onOpenChannel,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly catalog: readonly StarterCatalogEntry[];
  readonly installedIds: ReadonlySet<string>;
  readonly remoteMachineId: string | null;
  readonly busyKey: string | null;
  readonly onOpenChannel?: ((platform: string) => void) | undefined;
}) {
  const t = useWebT();
  const [search, setSearch] = useState("");
  const needle = search.trim().toLowerCase();

  const visible = catalog.filter(
    (entry) =>
      (needle.length > 0 || entry.category !== "first_party_channel") &&
      (needle.length === 0 ||
        entry.displayName.toLowerCase().includes(needle) ||
        entry.description.toLowerCase().includes(needle) ||
        entry.id.toLowerCase().includes(needle)),
  );

  const groups = (
    [
      {
        id: "first_party_channel",
        titleKey: "settings.connectors.catalog.groupBuiltIn" as const,
        items: visible.filter((e) => e.category === "first_party_channel"),
      },
      {
        id: "official_remote_mcp",
        titleKey: "settings.connectors.catalog.groupOfficialRemote" as const,
        items: visible.filter((e) => e.category === "official_remote_mcp"),
      },
      {
        id: "google_workspace",
        titleKey: "settings.connectors.catalog.groupGoogleWorkspace" as const,
        items: visible.filter((e) => e.category === "google_workspace"),
      },
      {
        id: "local_desktop_mcp",
        titleKey: "settings.connectors.catalog.groupLocalDesktop" as const,
        items: visible.filter((e) => e.category === "local_desktop_mcp"),
      },
      {
        id: "declarative_template",
        titleKey: "settings.connectors.catalog.groupPhase2Recipes" as const,
        items: visible.filter((e) => e.category === "declarative_template"),
      },
    ] as const
  ).filter((g) => g.items.length > 0);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPopup className="max-w-2xl" data-connector-catalog-dialog="">
        <DialogHeader>
          <DialogTitle>{t("settings.connectors.catalog.title")}</DialogTitle>
          <DialogDescription>{t("settings.connectors.catalog.description")}</DialogDescription>
        </DialogHeader>
        <DialogPanel className="flex max-h-[68vh] flex-col gap-4 overflow-y-auto py-2">
          <Input
            aria-label={t("settings.connectors.catalog.searchPlaceholder")}
            placeholder={t("settings.connectors.catalog.searchPlaceholder")}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          {groups.map((group) => (
            <div key={group.id} className="flex flex-col gap-2">
              <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                {t(group.titleKey)}
              </h4>
              <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                {group.items.map((entry) => {
                  const installed = installedIds.has(entry.id);
                  const isPhase2 = entry.availability === "phase2_declarative";
                  const isBusy = busyKey === `install:${entry.id}`;
                  return (
                    <div
                      key={entry.id}
                      data-catalog-entry={entry.id}
                      className="flex h-full min-w-0 flex-col justify-between gap-2.5 rounded-xl border border-border bg-card p-3.5"
                    >
                      <div className="flex min-w-0 flex-col gap-1.5">
                        <div className="flex min-w-0 items-start gap-2.5">
                          <ConnectorBrandChip connectorId={entry.id} presetId={entry.id} size="md" />
                          <div className="flex min-w-0 flex-1 flex-col gap-1">
                            <span className="truncate text-sm font-medium text-foreground">
                              {entry.displayName}
                            </span>
                            <div className="flex min-w-0 flex-wrap items-center gap-1">
                              <Badge
                                variant="outline"
                                className="h-5 max-w-[132px] shrink-0 overflow-hidden whitespace-nowrap"
                              >
                                <span className="truncate">{t(authModeLabelKey(entry.authMode))}</span>
                              </Badge>
                              {entry.requiresDraftToSendApproval ? (
                                <Badge
                                  variant="warning"
                                  className="h-5 max-w-[136px] shrink-0 overflow-hidden whitespace-nowrap"
                                >
                                  <span className="truncate">
                                    {t("settings.connectors.draftSendGuardBadge")}
                                  </span>
                                </Badge>
                              ) : null}
                              {entry.macosOnly && entry.authMode !== "local_stdio" ? (
                                <Badge
                                  variant="outline"
                                  className="h-5 max-w-[96px] shrink-0 overflow-hidden whitespace-nowrap"
                                >
                                  <span className="truncate">
                                    {t("settings.connectors.macosBadge")}
                                  </span>
                                </Badge>
                              ) : null}
                            </div>
                          </div>
                        </div>
                        <p className="line-clamp-2 text-xs leading-relaxed text-muted-foreground">
                          {entry.description}
                        </p>
                        {entry.guidanceNote ? (
                          <p className="line-clamp-2 text-xs leading-relaxed text-muted-foreground/90">
                            {entry.guidanceNote}
                          </p>
                        ) : null}
                      </div>
                      <div className="flex items-center justify-end gap-2 pt-1">
                        {entry.category === "first_party_channel" ? (
                          <Button
                            size="sm"
                            variant="outline"
                            data-catalog-open-builtin={entry.id}
                            onClick={() => {
                              const platform = entry.channelPlatform ?? entry.id;
                              onOpenChange(false);
                              if (onOpenChannel) {
                                onOpenChannel(platform);
                              } else if (typeof window !== "undefined") {
                                window.location.assign(
                                  platform === "github"
                                    ? "/settings/source-control"
                                    : `/settings/bots-channels?channel=${platform}`,
                                );
                              }
                            }}
                          >
                            {entry.id === "github"
                              ? t("settings.connectors.openSourceControl")
                              : t("settings.connectors.openChannels")}
                          </Button>
                        ) : isPhase2 ? (
                          <Badge
                            variant="outline"
                            className="h-5 max-w-[136px] shrink-0 overflow-hidden whitespace-nowrap"
                          >
                            <span className="truncate">
                              {t("settings.connectors.catalog.phase2Badge")}
                            </span>
                          </Badge>
                        ) : installed ? (
                          <Badge
                            variant="default"
                            className="h-5 max-w-[116px] shrink-0 overflow-hidden whitespace-nowrap"
                          >
                            <span className="truncate">
                              {t("settings.connectors.catalog.installedBadge")}
                            </span>
                          </Badge>
                        ) : (
                          <Button
                            size="sm"
                            disabled={busyKey !== null || remoteMachineId !== null}
                            data-catalog-install-btn={entry.id}
                            onClick={() =>
                              void installCatalogConnector(
                                remoteMachineId,
                                entry.id,
                                remoteMachineId ?? undefined,
                              )
                            }
                          >
                            {isBusy
                              ? t("settings.connectors.catalog.installing")
                              : t("settings.connectors.catalog.addButton")}
                          </Button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          ))}
        </DialogPanel>
        <DialogFooter>
          <Button variant="outline" size="sm" onClick={() => onOpenChange(false)}>
            {t("settings.connectors.catalog.close")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

export function ConnectorsHubSection({
  remoteMachineId,
  targetLabel,
  isLive,
  onOpenChannel,
}: ConnectorsHubSectionProps): ReactNode {
  const t = useWebT();
  const [filter, setFilter] = useState<HubFilter>("all");
  const [catalogOpen, setCatalogOpen] = useState(false);
  const snap = useConnectorsSnapshot(remoteMachineId, isLive);
  const readOnlyRemote = remoteMachineId !== null;

  const connectors = snap.data?.connectors ?? [];
  const catalog = snap.data?.catalog ?? [];
  const channels = snap.data?.channels ?? [];
  const standingGrants = snap.data?.standingGrants ?? [];
  const pendingApprovals = snap.data?.pendingApprovals ?? [];
  const installedIds = new Set(connectors.map((c) => c.id));

  return (
    <SettingsSection
      id="connectors-hub"
      title={t("settings.connectors.hubTitle")}
      headerAction={
        <div className="flex flex-wrap items-center gap-2">
          <Badge
            variant="outline"
            data-connectors-machine-scope=""
            className="h-6 max-w-[180px] shrink-0 overflow-hidden whitespace-nowrap"
          >
            <span className="truncate">{targetLabel}</span>
          </Badge>
          <Button
            size="sm"
            variant="outline"
            disabled={!isLive || snap.status === "loading"}
            onClick={() => void refreshConnectors(remoteMachineId)}
          >
            {t("settings.connectors.actionRefresh")}
          </Button>
          <Button
            size="sm"
            disabled={!isLive || readOnlyRemote}
            data-connectors-add-btn=""
            onClick={() => setCatalogOpen(true)}
          >
            <PlusIcon />
            <span>{t("settings.connectors.actionAdd")}</span>
          </Button>
        </div>
      }
    >
      {readOnlyRemote ? (
        <div
          role="status"
          data-connectors-remote-readonly=""
          className="border-b border-border/60 bg-muted/30 px-3 py-2 text-xs text-muted-foreground sm:px-4"
        >
          {t("settings.connectors.remoteReadOnlyBanner", { machine: targetLabel })}
        </div>
      ) : null}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border/60 px-3 py-2.5 sm:px-4">
        <div className="flex items-center gap-1.5" role="tablist" aria-label={t("settings.connectors.hubTitle")}>
          {(["all", "mcp", "channels"] as const).map((tab) => {
            const active = filter === tab;
            return (
              <button
                key={tab}
                type="button"
                role="tab"
                aria-selected={active}
                data-connectors-filter={tab}
                onClick={() => setFilter(tab)}
                className={
                  active
                    ? "h-7 shrink-0 whitespace-nowrap rounded-md bg-foreground px-2.5 text-xs font-medium text-background"
                    : "h-7 shrink-0 whitespace-nowrap rounded-md px-2.5 text-xs font-medium text-muted-foreground hover:bg-muted hover:text-foreground"
                }
              >
                {t(`settings.connectors.filter.${tab}`)}
              </button>
            );
          })}
        </div>
        <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
          <PlugIcon />
          <span>{t("settings.connectors.installedCount", { count: connectors.length })}</span>
        </span>
      </div>

      {snap.errorMessage ? (
        <div
          role="alert"
          data-connectors-error=""
          className="px-3 py-2 text-xs text-destructive sm:px-4"
        >
          {snap.errorMessage}
        </div>
      ) : null}

      {pendingApprovals.length > 0 ? (
        <div className="flex flex-col gap-3 border-b border-border/60 p-3 sm:p-4" data-connectors-approvals="">
          <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
            {t("settings.connectors.pendingApprovalsTitle")}
          </h4>
          {pendingApprovals.map((preview) => (
            <ConnectorApprovalCard
              key={preview.approvalId}
              preview={preview}
              busy={snap.busyKey !== null || readOnlyRemote}
              onDecide={(id, hash, approve) =>
                void decideConnectorApproval(remoteMachineId, {
                  approvalId: id,
                  approvalHash: hash,
                  approve,
                })
              }
            />
          ))}
        </div>
      ) : null}

      {filter !== "channels" ? (
        connectors.length === 0 ? (
          <SettingsRow
            title={t("settings.connectors.emptyTitle")}
            description={t("settings.connectors.emptyDescription")}
            control={
              <Button
                size="sm"
                variant="outline"
                disabled={!isLive || readOnlyRemote}
                onClick={() => setCatalogOpen(true)}
              >
                {t("settings.connectors.openCatalog")}
              </Button>
            }
          />
        ) : (
          <div>
            {connectors.map((connector) => (
              <InstalledConnectorCard
                key={`${remoteMachineId ?? "local"}:${connector.id}`}
                connector={connector}
                remoteMachineId={remoteMachineId}
                readOnlyRemote={readOnlyRemote}
                busyKey={snap.busyKey}
              />
            ))}
          </div>
        )
      ) : null}

      {filter !== "mcp" && channels.length > 0 ? (
        <div className="border-t border-border/60 px-3 py-3 sm:px-4" data-connectors-channels="">
          <div className="mb-2 flex items-center justify-between">
            <span className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
              {t("settings.connectors.channelsGroupTitle")}
            </span>
          </div>
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            {channels.map((ch) => {
              const isGithub = ch.platform === "github";
              const openTarget = () => {
                if (onOpenChannel) {
                  onOpenChannel(ch.platform);
                } else if (typeof window !== "undefined") {
                  window.location.assign(ch.settingsPath);
                }
              };
              return (
                <div
                  key={ch.platform}
                  data-connector-channel={ch.platform}
                  className="flex min-w-0 flex-col justify-between gap-2.5 rounded-lg border border-border/70 bg-muted/30 px-3 py-2.5 text-xs"
                >
                  <div className="flex min-w-0 items-center justify-between gap-2">
                    <div className="flex min-w-0 flex-1 items-center gap-2.5">
                      <ConnectorBrandChip connectorId={ch.platform} size="md" />
                      <span className="min-w-0 truncate text-sm font-medium text-foreground">
                        {ch.displayName}
                      </span>
                    </div>
                    <Badge
                      variant="outline"
                      className="h-5 max-w-[88px] shrink-0 overflow-hidden px-1.5 whitespace-nowrap"
                    >
                      <span className="truncate">
                        {t("settings.connectors.builtinBadge")}
                      </span>
                    </Badge>
                  </div>
                  <div className="flex min-w-0 items-center justify-between gap-2">
                    <Badge
                      variant={ch.connected ? "default" : "outline"}
                      className="h-5 max-w-[116px] shrink-0 overflow-hidden px-1.5 whitespace-nowrap"
                    >
                      <span className="truncate">
                        {ch.connected
                          ? t("settings.connectors.channelConnected")
                          : t("settings.connectors.channelNotConnected")}
                      </span>
                    </Badge>
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 max-w-[176px] shrink-0 overflow-hidden px-2.5 text-xs whitespace-nowrap"
                      data-connector-channel-open={ch.platform}
                      aria-label={
                        isGithub
                          ? t("settings.connectors.openSourceControlSettings", {
                              name: ch.displayName,
                            })
                          : t("settings.connectors.openChannelSettings", { name: ch.displayName })
                      }
                      onClick={openTarget}
                    >
                      <span className="truncate">
                        {isGithub
                          ? t("settings.connectors.openSourceControl")
                          : t("settings.connectors.openChannels")}
                      </span>
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      ) : null}

      {standingGrants.length > 0 ? (
        <div className="border-t border-border/60 px-3 py-3 sm:px-4" data-connectors-standing-grants="">
          <h4 className="mb-2 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
            {t("settings.connectors.standingGrantsTitle")}
          </h4>
          <div className="flex flex-col gap-2">
            {standingGrants.map((grant) => (
              <div
                key={grant.grantId}
                className="flex min-w-0 items-center justify-between gap-2.5 rounded-lg border border-border/70 bg-muted/30 px-3 py-2 text-xs"
              >
                <div className="flex min-w-0 flex-1 items-center gap-2">
                  <ConnectorBrandChip connectorId={grant.connectorId} size="sm" />
                  <span className="min-w-0 truncate text-foreground">
                    <span className="font-mono">{grant.connectorId}</span>
                    <span className="mx-1 text-muted-foreground">·</span>
                    <span className="font-mono">{grant.accountId}</span>
                    <span className="mx-1 text-muted-foreground">·</span>
                    <span className="font-medium">{grant.action}</span>
                    <span className="mx-1 text-muted-foreground">→</span>
                    <span>{grant.recipientOrTarget}</span>
                  </span>
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  className="shrink-0 whitespace-nowrap"
                  disabled={snap.busyKey !== null || readOnlyRemote}
                  onClick={() => void revokeStandingGrant(remoteMachineId, grant.grantId)}
                >
                  {t("settings.connectors.revokeGrant")}
                </Button>
              </div>
            ))}
          </div>
        </div>
      ) : null}

      <StarterCatalogDialog
        open={catalogOpen}
        onOpenChange={setCatalogOpen}
        catalog={catalog}
        installedIds={installedIds}
        remoteMachineId={remoteMachineId}
        busyKey={snap.busyKey}
        onOpenChannel={onOpenChannel}
      />
    </SettingsSection>
  );
}
