import type { V1ProviderSubagentRowProps } from "../surfaces.types";
import type { ReactNode } from "react";
import { V1ProviderSubagentRow } from "./V1ProviderSubagentRow";
import { ProviderInstanceIcon } from "../../../components/chat/ProviderInstanceIcon";
import { deriveProviderInstanceEntries } from "../../../providerInstances";
import { tryToServerProvider } from "../providerPort";
import { ProviderGlyph } from "@goat2/provider-icons";
import { Button } from "../../../components/ui/button";
import { ArrowUpRightIcon } from "../../../components/solar";
import { useWebT } from "../../../../i18n/index.ts";

// The default remains the lifted row. App-owned children can supply their face.
export function V1AgentInlineRow({ avatar, onOpenAgent, ...props }: V1ProviderSubagentRowProps & {
  readonly avatar?: ReactNode;
  readonly onOpenAgent?: (() => void) | null;
}) {
  const t = useWebT();
  const rowProps = onOpenAgent ? {
    ...props,
    onOpenParent: null,
    actions: <>{props.actions}<Button size="sm" variant="ghost" onClick={onOpenAgent} aria-label={t("agents.row.open")}><ArrowUpRightIcon /><span className="@max-[320px]/composer-surface:sr-only">{t("agents.row.open")}</span></Button></>,
  } : props;
  if (!avatar) return <V1ProviderSubagentRow {...rowProps} />;
  return (
    <div className="relative">
      <span className="absolute start-5 top-4 z-10">{avatar}</span>
      <div className="[&>div]:ps-11"><V1ProviderSubagentRow {...rowProps} provider={null} /></div>
    </div>
  );
}

export function V1AgentProviderIcon({ provider, driver }: {
  readonly provider: V1ProviderSubagentRowProps["provider"];
  readonly driver?: string | null;
}) {
  const decoded = provider ? tryToServerProvider(provider) : null;
  const entry = decoded ? deriveProviderInstanceEntries([decoded])[0] : null;
  if (!entry) return <span data-provider-fallback={driver ?? "unknown"}><ProviderGlyph driver={driver || "?"} size={16} /></span>;
  return (
    <ProviderInstanceIcon
      driverKind={entry.driverKind}
      displayName={entry.displayName}
      accentColor={entry.accentColor}
      acpRegistryAgentId={entry.acpRegistryAgentId}
      acpRegistryIconUrl={entry.acpRegistryIconUrl}
      showBadge={false}
      className="size-4 shrink-0"
      iconClassName="size-4"
    />
  );
}
