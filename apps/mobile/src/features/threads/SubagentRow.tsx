import { scheduledMemoryAccess } from "../settings/scheduledTaskPresentation";
import { scopeProjectRef, scopeThreadRef } from "@goat2/client-runtime/environment";
import {
  normalizeProviderAccentColor,
  resolveProviderInstanceDisplayName,
  shouldShowInstanceBadge,
} from "@goat2/client-runtime/state/provider-instance-display";
import {
  resolveSubagentMetadata,
  subagentCardDetail,
} from "@goat2/client-runtime/state/subagent-display";
import { formatSubagentEffort } from "@goat2/client-runtime/state/thread-execution";
import type { EnvironmentId, OrchestrationV2Subagent } from "@goat2/contracts";
import type { ReactNode } from "react";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { ProviderIcon, ProviderInstanceIcon } from "../../components/ProviderIcon";
import { cn } from "../../lib/cn";
import { useEnvironmentServerConfig, useProject, useQuietThreadShell } from "../../state/entities";
import { SUBAGENT_TONE_TEXT_CLASS, SubagentStatusDot } from "./SubagentStatusDot";
import { useSafeGT } from "../../i18n/safeGT";
import { resolveSubagentRowPresentation } from "./threadAgentsPresentation";

type SubagentRowSubagent = Pick<
  OrchestrationV2Subagent,
  | "remote"
  | "currentMemoryAccess"
  | "memoryGrantCeiling"
  | "threadId"
  | "childThreadId"
  | "model"
  | "modelSelection"
  | "driver"
  | "providerInstanceId"
  | "title"
  | "prompt"
  | "status"
  | "progress"
  | "result"
>;

export function useSubagentProviders(environmentId: EnvironmentId) {
  const config = useEnvironmentServerConfig(environmentId);
  return (config?.providers ?? []).map((candidate) => {
    const rawConfig = config?.settings.providerInstances[candidate.instanceId]?.config;
    const instanceConfig =
      rawConfig !== null && typeof rawConfig === "object"
        ? (rawConfig as Readonly<Record<string, unknown>>)
        : null;
    const agentId = instanceConfig?.source === "local" ? undefined : instanceConfig?.agentId;
    return {
      ...candidate,
      driverKind: candidate.driver,
      accentColor: normalizeProviderAccentColor(candidate.accentColor),
      acpRegistryAgentId: typeof agentId === "string" ? agentId.trim() || undefined : undefined,
    };
  });
}

export type SubagentProviderList = ReturnType<typeof useSubagentProviders>;

export function SubagentRow(props: {
  readonly environmentId: EnvironmentId;
  readonly subagent: SubagentRowSubagent;
  readonly elapsed: ReactNode;
  /** Whether the row opens a thread; a remote child's depends on this app's connections. */
  readonly openable?: boolean;
  /** Optional hoisted provider list so sheets with 40+ agents do not remap serverConfig per row. */
  readonly providers?: SubagentProviderList;
}) {
  const gt = useSafeGT();
  const presentation = resolveSubagentRowPresentation(props.subagent, gt);
  const detail = subagentCardDetail(presentation.detail);
  return (
    <View className="flex-row gap-3">
      <View className="h-5 justify-center">
        <SubagentStatusDot tone={presentation.tone} placement="sheet" />
      </View>
      <View className="min-w-0 flex-1 gap-1">
        <View className="min-h-5 flex-row items-center gap-2">
          <View className="min-w-0 flex-1 flex-row items-baseline gap-1.5">
            <Text
              numberOfLines={1}
              className="min-w-0 shrink font-goat-medium text-sm text-foreground"
            >
              {presentation.title}
            </Text>
            <Text
              accessibilityElementsHidden
              importantForAccessibility="no"
              className="shrink-0 text-xs text-foreground-muted"
            >
              ·
            </Text>
            <Text
              className={cn(
                "shrink-0 text-xs font-goat-medium",
                SUBAGENT_TONE_TEXT_CLASS[presentation.tone],
              )}
            >
              {presentation.statusLabel}
            </Text>
          </View>
          {props.elapsed}
          {(props.openable ?? presentation.canOpenThread) ? (
            <SymbolView name="chevron.right" size={12} tintColorClassName="accent-icon-subtle" />
          ) : null}
        </View>
        <SubagentMetadata
          environmentId={props.environmentId}
          subagent={props.subagent}
          providers={props.providers}
        />
        <SubagentMemoryAccess subagent={props.subagent} />
        {detail ? (
          <Text
            numberOfLines={3}
            className={cn(
              "text-xs text-foreground-muted",
              presentation.tone === "failed" && SUBAGENT_TONE_TEXT_CLASS.failed,
            )}
          >
            {detail}
          </Text>
        ) : null}
      </View>
    </View>
  );
}

function SubagentMetadata(props: {
  readonly environmentId: EnvironmentId;
  readonly subagent: SubagentRowSubagent;
  readonly providers?: SubagentProviderList;
}) {
  if (props.providers !== undefined) {
    return (
      <SubagentMetadataBody
        environmentId={props.environmentId}
        subagent={props.subagent}
        providers={props.providers}
      />
    );
  }
  return (
    <SubagentMetadataWithConfig environmentId={props.environmentId} subagent={props.subagent} />
  );
}

function SubagentMetadataWithConfig(props: {
  readonly environmentId: EnvironmentId;
  readonly subagent: SubagentRowSubagent;
}) {
  const providers = useSubagentProviders(props.environmentId);
  return (
    <SubagentMetadataBody
      environmentId={props.environmentId}
      subagent={props.subagent}
      providers={providers}
    />
  );
}

function SubagentMetadataBody(props: {
  readonly environmentId: EnvironmentId;
  readonly subagent: SubagentRowSubagent;
  readonly providers: SubagentProviderList;
}) {
  const { environmentId, subagent, providers } = props;
  const provider = subagent.remote
    ? undefined
    : providers.find((candidate) => candidate.instanceId === subagent.providerInstanceId);
  const showBadge = provider !== undefined && shouldShowInstanceBadge(provider, providers);
  const driver = provider?.driver ?? (subagent.remote === undefined ? subagent.driver : undefined);
  const parent = useQuietThreadShell(scopeThreadRef(environmentId, subagent.threadId))?.source;
  const child = useQuietThreadShell(
    subagent.childThreadId === null ? null : scopeThreadRef(environmentId, subagent.childThreadId),
  )?.source;
  const parentProject = useProject(
    parent ? scopeProjectRef(environmentId, parent.projectId) : null,
  );
  const childProject = useProject(child ? scopeProjectRef(environmentId, child.projectId) : null);
  const selection = subagent.modelSelection;
  const { modelLabel, modelSlug, workspace } = resolveSubagentMetadata({
    model: subagent.model,
    modelSelection: selection,
    provider,
    parentThread: parent,
    childThread: child,
    parentProject,
    childProject,
  });
  const effort = formatSubagentEffort({ modelSlug, modelSelection: selection, provider });
  return (
    <View className="min-w-0 flex-row items-center gap-1.5">
      {showBadge ? (
        <ProviderInstanceIcon
          provider={provider.driver}
          iconUrl={provider.iconUrl}
          size={12}
          displayName={resolveProviderInstanceDisplayName(provider)}
          accentColor={provider.accentColor}
          showBadge
        />
      ) : driver === undefined ? (
        <SymbolView name="person.2" size={11} tintColorClassName="accent-icon-muted" />
      ) : (
        <ProviderIcon provider={driver} iconUrl={provider?.iconUrl} size={12} />
      )}
      <Text className="min-w-0 shrink text-xs text-foreground-muted" numberOfLines={1}>
        {provider ? `${resolveProviderInstanceDisplayName(provider)} · ` : ""}
        {modelLabel}
        {effort ? ` · ${effort}` : ""}
      </Text>
      {workspace.map(({ label, value }) => (
        // Preserve the label against flattening without making it a separate accessibility stop.
        <View
          key={label}
          collapsable={false}
          accessibilityLabel={`${label}: ${value}`}
          className="min-w-0 shrink flex-row items-center gap-1.5"
        >
          <Text className="text-xs text-foreground-muted">·</Text>
          <SymbolView
            name={label === "Branch" ? "arrow.triangle.branch" : "folder"}
            size={11}
            tintColorClassName="accent-icon-muted"
          />
          <Text className="min-w-0 shrink text-xs text-foreground-muted" numberOfLines={1}>
            {value}
          </Text>
        </View>
      ))}
    </View>
  );
}

export function SubagentMemoryAccess({
  subagent,
}: {
  readonly subagent: Pick<OrchestrationV2Subagent, "memoryGrantCeiling" | "currentMemoryAccess">;
}) {
  const label = scheduledMemoryAccess(subagent);
  return label ? <Text className="text-xs text-foreground-muted">{label}</Text> : null;
}
