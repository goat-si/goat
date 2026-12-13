import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { useNowMinuteMs } from "../../lib/clock";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { getProviderClient } from "../../lib/providerClients";
import { EnvironmentId } from "@goat2/contracts";
import {
  collectExternalUsageLinks,
  cursorUsageWindowDetails,
  formatDuration,
  formatResetsIn,
  paceRemainingPercent,
  remainingPercent,
  type LimitPoolWindow,
} from "@goat2/shared/usageLimits";
import {
  limitBoard,
  type LimitBoardGroup,
  type LimitBoardRow,
  type LimitBoardSection,
} from "@goat2/shared/usageLimitsBoard";
import { Fragment, type ReactNode, useState } from "react";
import { Pressable, View } from "react-native";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { ProviderIcon } from "../../components/ProviderIcon";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { environmentPresentations } from "../../state/presentation";
import { ResetCredits } from "./UsageLimitsSection";
import { ZeroSpendCap } from "./UsageLimitDetails";
import { withInferredRollingAccountKeys } from "./inferredLimitAccounts";
import { usageProviderKind, useProviderColors } from "./usageProviders";

const DRIVER_LABEL: Partial<Record<string, string>> = {
  codex: "Codex",
  claudeAgent: "Claude",
  antigravity: "Antigravity",
};

function originLabel(kind: LimitBoardGroup["kind"], gt: SafeGTFn): string {
  switch (kind) {
    case "pool":
      return gt("Shared pool");
    case "login":
      return gt("Direct login");
    case "proxy":
      return gt("Proxy");
  }
}

function rowStatusLabel(status: LimitBoardRow["status"], gt: SafeGTFn): string {
  switch (status) {
    case "ready":
      return gt("Ready");
    case "blocked":
      return gt("Blocked");
    case "unknown":
      return gt("No reading");
    case "paused":
      return gt("Paused");
    case "reauth":
      return gt("Sign in again");
  }
}

const STATUS_CLASS: Readonly<Record<LimitBoardRow["status"], string>> = {
  ready: "text-foreground",
  blocked: "text-danger-foreground",
  unknown: "text-foreground-muted",
  paused: "text-foreground-muted",
  reauth: "text-warning-foreground",
};

const VERDICT_CLASS = {
  ready: "text-foreground-muted",
  blocked: "text-danger-foreground",
  unknown: "text-foreground-muted",
} as const;

function rowName(row: LimitBoardRow) {
  if (row.name) return row.name;
  if (row.email) return "••••••@••••••";
  return DRIVER_LABEL[row.driver] ?? getProviderClient(row.driver)?.label ?? String(row.driver);
}

function LimitRow({
  row,
  group,
  color,
  now,
  environmentIds,
}: {
  readonly row: LimitBoardRow;
  readonly group: LimitBoardGroup;
  readonly color: string;
  readonly now: number;
  readonly environmentIds: readonly string[] | null;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const cells = group.windows.flatMap((window) => {
    const member = window.columns.find((column) => column.account.key === row.account?.key);
    return member?.window ? [{ pool: window, window: member.window }] : [];
  });
  const statusLabel = rowStatusLabel(row.status, gt);
  const details = [
    row.plan && !row.name?.toLowerCase().includes(row.plan.toLowerCase()) ? row.plan : null,
    row.status === "blocked"
      ? row.releaseAt === null
        ? gt("Release time unknown")
        : gt("Frees in {duration}", { duration: formatDuration(row.releaseAt - now) })
      : null,
    row.note ?? null,
    row.alsoVia.length > 0 ? gt("Also via {sources}", { sources: row.alsoVia.join(", ") }) : null,
  ].filter((detail) => detail !== null);
  const body = (
    <View className="gap-1.5 py-3">
      <View className="flex-row items-center gap-2">
        <Text numberOfLines={1} className="min-w-0 flex-1 text-sm font-goat-medium text-foreground">
          {rowName(row)}
        </Text>
        <View className="rounded-md bg-subtle px-1.5 py-0.5">
          <Text className={`text-xs font-goat-medium ${STATUS_CLASS[row.status]}`}>
            {statusLabel}
          </Text>
        </View>
      </View>
      {details.length > 0 ? (
        <Text numberOfLines={2} className="text-xs text-foreground-muted">
          {details.join(" · ")}
        </Text>
      ) : null}
      {cells.map(({ pool, window }) => {
        const remaining = remainingPercent(window);
        const fullLabel = cursorUsageWindowDetails(pool.id, group.pool)?.label ?? pool.label;
        const sepIdx = fullLabel.lastIndexOf("·");
        const prefix = sepIdx > 0 ? fullLabel.slice(0, sepIdx).trim() : null;
        const suffix = sepIdx > 0 ? fullLabel.slice(sepIdx + 1).trim() : null;
        return (
          <View key={`${pool.kind}:${pool.id}`} className="flex-row items-center gap-2">
            {prefix && suffix ? (
              <View className="w-28 flex-row items-center">
                <Text numberOfLines={1} className="min-w-0 shrink text-xs text-foreground-muted">
                  {prefix}
                </Text>
                <Text numberOfLines={1} className="shrink-0 text-xs text-foreground-muted">
                  {" · "}
                </Text>
                <Text numberOfLines={1} className="shrink-0 text-xs font-goat-medium text-foreground">
                  {suffix}
                </Text>
              </View>
            ) : (
              <Text numberOfLines={1} className="w-28 text-xs text-foreground-muted">
                {fullLabel}
              </Text>
            )}
            <View className="h-1 min-w-0 flex-1 overflow-hidden rounded-full bg-subtle">
              <View
                className="h-full rounded-full"
                style={{ width: `${remaining}%`, backgroundColor: color }}
              />
            </View>
            <Text className="w-16 text-right text-xs font-goat-medium tabular-nums text-foreground">
              {gt("{percent}% left", { percent: remaining })}
            </Text>
            <Text className="w-14 text-right text-xs tabular-nums text-foreground-muted">
              {formatResetsIn(window, now)?.replace("resets in ", "↻ ") ?? ""}
            </Text>
          </View>
        );
      })}
    </View>
  );
  const first = cells[0];
  const account = row.account;
  if (!account) return body;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={`${rowName(row)}, ${statusLabel}${cells.map(({ pool, window }) => `, ${pool.label} ${gt("{percent}% left", { percent: remainingPercent(window) })}`).join("")}`}
      accessibilityHint={gt("Show account details")}
      onPress={() =>
        navigation.navigate("SettingsUsageAccount", {
          accountKey: account.key,
          ...(first ? { windowId: first.pool.id, windowKind: first.pool.kind } : {}),
          environmentIds,
        })
      }
      className="active:opacity-60"
    >
      {body}
    </Pressable>
  );
}

function LimitGroupCard({
  group,
  color,
  now,
  environmentIds,
}: {
  readonly group: LimitBoardGroup;
  readonly color: string;
  readonly now: number;
  readonly environmentIds: readonly string[] | null;
}) {
  const gt = useSafeGT();
  return (
    <View className="gap-1 rounded-[24px] border-continuous bg-grouped-card px-4 pt-3 pb-1">
      <View className="flex-row flex-wrap items-center gap-x-2 gap-y-1">
        <View className="rounded-md bg-subtle-strong px-1.5 py-0.5">
          <Text className="text-xs font-goat-medium text-foreground">
            {originLabel(group.kind, gt)}
          </Text>
        </View>
        <Text className="text-sm font-goat-medium text-foreground">{group.title}</Text>
      </View>
      {group.detail ? <Text className="text-xs text-foreground-muted">{group.detail}</Text> : null}
      {group.poolReadings ? (
        <Text className="text-xs tabular-nums text-foreground-muted">
          {gt("OpenCodex reports {readings}", { readings: group.poolReadings })}
        </Text>
      ) : null}
      {group.windows.length > 0 ? (
        <Text className="text-xs tabular-nums text-foreground-muted">
          {group.windows
            .map(
              (window) =>
                `${window.label} ${gt("{percent}% left", { percent: window.remainingPercent })}`,
            )
            .join(" · ")}
        </Text>
      ) : null}
      {group.unreadable ? (
        <Text className="py-2 text-xs text-warning-foreground">
          {gt(
            "GOAT can't read this pool, so its accounts and limits are hidden. {detail}",
            { detail: group.unreadable },
          )}
        </Text>
      ) : null}
      {group.blocks.map((block) => (
        <Text key={block} className="text-xs font-goat-medium text-danger-foreground">
          {block}
        </Text>
      ))}
      {group.rows.map((row, index) => (
        <View key={row.key} className={index === 0 ? undefined : "border-t border-border-subtle"}>
          <LimitRow
            row={row}
            group={group}
            color={color}
            now={now}
            environmentIds={environmentIds}
          />
        </View>
      ))}
      {group.rows.length === 0 && !group.unreadable ? (
        <Text className="pb-3 text-xs text-foreground-muted">{gt("No accounts reported.")}</Text>
      ) : null}
    </View>
  );
}

function LimitSectionView({
  section,
  color,
  now,
  environmentIds,
}: {
  readonly section: LimitBoardSection;
  readonly color: string;
  readonly now: number;
  readonly environmentIds: readonly string[] | null;
}) {
  return (
    <View className="gap-3">
      <View className="gap-0.5 px-1">
        <View className="flex-row items-center gap-2">
          <ProviderIcon provider={section.driver} size={18} />
          <Text className="text-base font-goat-medium text-foreground">
            {DRIVER_LABEL[section.driver] ??
              getProviderClient(section.driver)?.label ??
              section.driver}
          </Text>
        </View>
        <Text className={`text-sm ${VERDICT_CLASS[section.verdict.tone]}`}>
          {section.verdict.text}
        </Text>
      </View>
      {section.groups.map((group) => (
        <LimitGroupCard
          key={group.key}
          group={group}
          color={color}
          now={now}
          environmentIds={environmentIds}
        />
      ))}
    </View>
  );
}

export function UsageLimitsSection({
  now,
  failedLabels,
  selectedEnvironmentIds,
  cursorPrompt,
}: {
  readonly now: number;
  readonly failedLabels: readonly string[];
  readonly selectedEnvironmentIds: ReadonlySet<EnvironmentId> | null;
  readonly cursorPrompt?: ReactNode;
}) {
  const gt = useSafeGT();
  const presentations = useAtomValue(environmentPresentations.presentationsWithProvidersAtom);
  const selected =
    selectedEnvironmentIds === null
      ? presentations
      : new Map([...presentations].filter(([id]) => selectedEnvironmentIds.has(id)));
  const { sections, notices } = limitBoard(withInferredRollingAccountKeys(selected), now);
  const externalLinks = collectExternalUsageLinks(selected);
  const colors = useProviderColors();
  const environmentIds = selectedEnvironmentIds === null ? null : [...selectedEnvironmentIds];
  const cursorPromptAt =
    Math.max(
      sections.findIndex((section) => section.driver === "codex"),
      sections.findIndex((section) => section.driver === "claudeAgent"),
    ) + 1;
  return (
    <View className="gap-6">
      {sections.length === 0 &&
      notices.length === 0 &&
      failedLabels.length === 0 &&
      !cursorPrompt &&
      externalLinks.length === 0 ? (
        <Text className="py-12 text-center text-base text-foreground-muted">
          {selected.size === 0
            ? gt("Select an environment to see limits.")
            : gt("No provider on the selected environments reports subscription limits.")}
        </Text>
      ) : null}
      {sections.map((section, index) => (
        <Fragment key={section.driver}>
          {index === cursorPromptAt ? cursorPrompt : null}
          <LimitSectionView
            section={section}
            color={colors[usageProviderKind(section.driver) ?? "codex"]}
            now={now}
            environmentIds={environmentIds}
          />
        </Fragment>
      ))}
      {cursorPromptAt === sections.length ? cursorPrompt : null}
      {externalLinks.map((link) => (
        <View key={link.url} className="gap-3 rounded-xl border border-border-subtle p-4">
          <Text className="text-base font-goat-medium text-foreground">{link.label}</Text>
          <Text className="text-xs text-foreground-muted">{link.accounts.join(", ")}</Text>
          {link.message ? (
            <Text className="text-sm text-foreground-muted">{link.message}</Text>
          ) : null}
          <Pressable
            accessibilityRole="link"
            className="min-h-11 justify-center"
            onPress={() => void tryOpenExternalUrl(link.url)}
          >
            <Text className="text-sm font-goat-medium text-primary">{gt("Manage usage")}</Text>
          </Pressable>
        </View>
      ))}
      {notices.length > 0 || failedLabels.length > 0 ? (
        <View
          accessible
          accessibilityRole="alert"
          accessibilityLiveRegion="polite"
          className="flex-row items-start gap-2 rounded-xl border border-warning-border bg-warning px-3.5 py-3"
        >
          <SymbolView
            name="exclamationmark.triangle"
            size={16}
            tintColorClassName="accent-warning-foreground"
          />
          <View className="min-w-0 flex-1 gap-0.5">
            {notices.map((notice) => (
              <Text key={notice} className="text-sm font-goat-medium text-warning-foreground">
                {notice}
              </Text>
            ))}
            {failedLabels.length > 0 ? (
              <Text className="text-sm font-goat-medium text-warning-foreground">
                {gt("{machines} could not refresh limits. Showing the last known values.", {
                  machines: failedLabels.join(", "),
                })}
              </Text>
            ) : null}
          </View>
        </View>
      ) : null}
    </View>
  );
}

type AccountScreenProps = StaticScreenProps<{
  accountKey: string;
  windowId?: string;
  windowKind?: LimitPoolWindow["kind"];
  environmentIds: readonly string[] | null;
}>;

export function UsageLimitAccountScreen({ route }: AccountScreenProps) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const presentations = useAtomValue(environmentPresentations.presentationsWithProvidersAtom);
  const { accountKey, windowId, windowKind, environmentIds } = route.params;
  const now = useNowMinuteMs();
  const selectedIds =
    environmentIds === null ? null : new Set(environmentIds.map((id) => EnvironmentId.make(id)));
  const selected =
    selectedIds === null
      ? presentations
      : new Map([...presentations].filter(([id]) => selectedIds.has(id)));
  // The same group the Limits row came from, so its columns match what the row showed.
  const group = limitBoard(withInferredRollingAccountKeys(selected), now)
    .sections.flatMap((section) => section.groups)
    .find((candidate) => candidate.rows.some((row) => row.account?.key === accountKey));
  const account = group?.rows.find((row) => row.account?.key === accountKey)?.account ?? undefined;
  const pool = group?.windows.find(
    (candidate) => candidate.id === windowId && candidate.kind === windowKind,
  );
  const window =
    pool?.columns.find((member) => member.account.key === accountKey)?.window ?? undefined;
  const evenPace = window ? paceRemainingPercent(window, now) : null;
  const reset = pool?.resets.find((candidate) => candidate.member.account.key === accountKey);
  const [revealed, setRevealed] = useState(false);
  return (
    <SettingsScreen title={gt("Account")}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerClassName="gap-5 p-5"
        contentContainerStyle={{ paddingBottom: insets.bottom + 24 }}
      >
        {!account ? (
          <Text className="text-base text-foreground-muted">
            {gt("This account is no longer reporting limits on the selected environments.")}
          </Text>
        ) : (
          <>
            <View className="gap-2">
              <View className="flex-row items-center gap-2">
                <ProviderIcon provider={account.driver} size={24} />
                <Text className="flex-1 text-xl font-goat-bold text-foreground">
                  {account.poolName ??
                    account.displayName ??
                    DRIVER_LABEL[account.driver] ??
                    getProviderClient(account.driver)?.label ??
                    account.driver}
                </Text>
              </View>
              {account.email ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={
                    revealed ? gt("Hide account email") : gt("Reveal account email")
                  }
                  onPress={() => setRevealed((value) => !value)}
                  className="min-h-[44px] justify-center"
                >
                  <Text className="text-sm text-foreground-muted">
                    {revealed ? account.email : "••••••@••••••"}
                  </Text>
                </Pressable>
              ) : null}
              {account.plan ? (
                <Text selectable className="text-sm text-foreground-muted">
                  {account.plan}
                </Text>
              ) : null}
            </View>
            {account.limits.zeroSpendCap ? <ZeroSpendCap /> : null}
            {window ? (
              <View className="gap-3 rounded-[24px] border-continuous bg-grouped-card p-4">
                <Text className="text-sm font-goat-medium text-foreground">{window.label}</Text>
                <Text className="text-3xl font-goat-bold tabular-nums text-foreground">
                  {gt("{percent}% left", { percent: remainingPercent(window) })}
                </Text>
                {window.resetsAt ? (
                  <Text selectable className="text-sm text-foreground-muted">
                    {gt("Resets {time}", {
                      time: new Date(window.resetsAt).toLocaleString(undefined, {
                        dateStyle: "medium",
                        timeStyle: "short",
                      }),
                    })}
                  </Text>
                ) : null}
                {evenPace !== null ? (
                  <Text className="text-sm text-foreground-muted">
                    {gt("Even pace: {percent}% left by now", { percent: evenPace })}
                  </Text>
                ) : null}
                {reset && reset.restoresPercent > 0 ? (
                  <Text className="text-sm text-foreground-muted">
                    {gt("Restores {percent}% of the pool", { percent: reset.restoresPercent })}
                  </Text>
                ) : null}
              </View>
            ) : null}
            <View className="gap-2 rounded-[24px] border-continuous bg-grouped-card p-4">
              <Text className="text-sm font-goat-medium text-foreground">
                {account.environments.length ? gt("Signed in") : gt("Source")}
              </Text>
              {account.environments.length ? (
                account.environments.map((environment) => (
                  <Text key={environment.environmentId} className="text-sm text-foreground-muted">
                    {environment.label}
                  </Text>
                ))
              ) : (
                <Text className="text-sm text-foreground-muted">{account.sourceLabel}</Text>
              )}
            </View>
            {account.redeem && account.limits.resetCredits ? (
              <View className="gap-3 rounded-[24px] border-continuous bg-grouped-card p-4">
                <Text className="text-sm font-goat-medium text-foreground">
                  {gt("Reset credits")}
                </Text>
                <ResetCredits
                  key={account.key}
                  environmentId={account.redeem.environmentId}
                  input={account.redeem.input}
                  credits={account.limits.resetCredits}
                  now={now}
                />
              </View>
            ) : null}
          </>
        )}
      </ScrollView>
    </SettingsScreen>
  );
}
