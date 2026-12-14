// Starter Connector Catalog dialog for Web & Desktop Connectors Hub.
// Built-in 1st-party integrations (GitHub, Slack, Discord, Telegram) redirect directly to their
// native Settings pages instead of duplicating external MCP/OAuth setup forms.
import type { ConnectorAuthMode, StarterCatalogEntry } from "@goat2/contracts-rs";
import { useState, type ReactNode } from "react";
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
import { useWebT } from "../../i18n/index.ts";
import { ConnectorBrandChip } from "./ConnectorBrandChip.tsx";
import { installCatalogConnector } from "./connectorsStore.ts";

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

export function StarterCatalogDialog({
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
}): ReactNode {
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
