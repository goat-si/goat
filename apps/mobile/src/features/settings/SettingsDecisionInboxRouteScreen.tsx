import { useState } from "react";
import { View } from "react-native";
import { useNavigation } from "@react-navigation/native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { DecisionItem, EnvironmentId } from "@goat2/contracts";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import {
  AndroidSettingsEnvironmentFilter,
  SettingsEnvironmentFilterHeader,
} from "./components/SettingsEnvironmentFilterHeader";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import { useSettingsEnvironmentFilter } from "./settings-environment-filter";
import { useGT } from "../../i18n/I18nProvider";
import { useFormattingLocale, type SafeGTFn } from "../../i18n/safeGT";
import { formatSettingsError } from "./components/settingsErrorCopy";

function decisionStatusLabel(status: DecisionItem["status"], gt: SafeGTFn): string {
  switch (status) {
    case "open":
      return gt("Open");
    case "answered":
      return gt("Answered");
    case "expired":
      return gt("Expired");
    case "withdrawn":
      return gt("Withdrawn");
  }
}

function decisionProfileLabel(profile: string, gt: SafeGTFn): string {
  switch (profile.trim().toLowerCase()) {
    case "owner":
      return gt("Owner");
    case "worker":
      return gt("Worker");
    case "operator":
      return gt("Operator");
    case "reviewer":
      return gt("Reviewer");
    case "admin":
      return gt("Admin");
    case "member":
      return gt("Member");
    case "maintainer":
      return gt("Maintainer");
    case "readonly":
    case "read-only":
      return gt("Read-only");
    default:
      return gt("Answer as: {profile}", { profile });
  }
}

export function SettingsDecisionInboxRouteScreen() {
  const gt = useGT();
  const { selectedTargets } = useSettingsEnvironmentFilter();
  const { savedConnectionsById } = useSavedRemoteConnections();
  const navigation = useNavigation();
  const [includeClosed, setIncludeClosed] = useState(false);
  const insets = useSafeAreaInsets();
  const nothingPaired = Object.keys(savedConnectionsById).length === 0;
  return (
    <>
      <SettingsEnvironmentFilterHeader />
      <SettingsScreen title={gt("Decision inbox")} trailing={<AndroidSettingsEnvironmentFilter />}>
        <ScrollView
          contentInsetAdjustmentBehavior="automatic"
          className="flex-1"
          contentContainerClassName="gap-5 px-5 pt-4"
          contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        >
          {selectedTargets.length === 0 ? (
            nothingPaired ? (
              <View className="gap-3">
                <Text className="text-base text-foreground-muted">
                  {gt("Pair a machine to see the decisions its agents ask for.")}
                </Text>
                <Button
                  label={gt("Pair a machine")}
                  onPress={() => navigation.navigate("SettingsEnvironmentNew", { intent: "hub" })}
                />
              </View>
            ) : (
              <Text className="text-base text-foreground-muted">
                {gt("Decisions show here when a paired machine is connected.")}
              </Text>
            )
          ) : (
            <>
              <Text className="text-sm text-foreground-muted">
                {gt("Decisions your agents asked for. Answer open decisions in the Inbox tab.")}
              </Text>
              <Button
                label={includeClosed ? gt("Show open only") : gt("Show answered and expired")}
                onPress={() => setIncludeClosed(!includeClosed)}
              />
              {selectedTargets.map((environment) => (
                <EnvironmentDecisions
                  key={environment.environmentId}
                  environmentId={environment.environmentId}
                  label={environment.label}
                  includeClosed={includeClosed}
                />
              ))}
            </>
          )}
        </ScrollView>
      </SettingsScreen>
    </>
  );
}

function EnvironmentDecisions({
  environmentId,
  label,
  includeClosed,
}: {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly includeClosed: boolean;
}) {
  const gt = useGT();
  const formattingLocale = useFormattingLocale();
  const query = useEnvironmentQuery(
    serverEnvironment.decisionItems({
      environmentId,
      input: { limit: 100, ...(includeClosed ? {} : { status: "open" as const }) },
    }),
  );
  return (
    <SettingsSection title={label}>
      <View className="gap-3 p-4">
        <Button label={gt("Refresh")} disabled={query.isPending} onPress={query.refresh} />
        {query.error ? (
          <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
            {formatSettingsError(query.error, gt("Could not load decisions. Try Refresh."))}
          </Text>
        ) : null}
        {query.data?.unavailableHosts.map((failure) => (
          <Text
            key={failure.host}
            accessibilityRole="alert"
            className="text-sm text-danger-foreground"
          >
            {failure.host}: {failure.message}
          </Text>
        ))}
        {!query.data ? (
          query.error ? (
            <Text className="text-base text-foreground-muted">
              {gt("Could not load decisions. Try Refresh.")}
            </Text>
          ) : (
            <View className="gap-2.5 py-1" accessibilityState={{ busy: true }}>
              <View className="h-3.5 w-2/5 rounded-full bg-subtle" />
              <View className="h-3 w-3/4 rounded-full bg-subtle" />
              <Text className="text-sm text-foreground-muted">{gt("Loading decisions…")}</Text>
            </View>
          )
        ) : query.data.items.length === 0 ? (
          <View className="gap-1 py-1">
            <Text className="text-base font-goat-medium text-foreground">
              {includeClosed ? gt("No decisions yet.") : gt("No open decisions.")}
            </Text>
            <Text className="text-sm text-foreground-muted">
              {includeClosed
                ? gt("Decisions requested by agents on this machine will appear here.")
                : gt("When an agent needs a choice or approval, it appears here and in the Inbox tab.")}
            </Text>
          </View>
        ) : (
          query.data.items.map((item) => (
            <View
              key={JSON.stringify([
                item.from.environmentId ?? environmentId,
                item.from.host,
                item.id,
              ])}
              className="gap-1 border-t border-border-subtle pt-3"
            >
              <Text className="text-lg font-goat-medium text-foreground">{item.title}</Text>
              <Text className="text-sm text-foreground-muted">{item.context}</Text>
              <Text className="text-sm text-foreground-muted">
                {decisionStatusLabel(item.status, gt)} · {decisionProfileLabel(item.requiredProfile, gt)}
                {item.humanRequired ? ` · ${gt("Human response required")}` : ""}
                {item.from.host ? ` · ${item.from.host}` : ""}
              </Text>
              {item.pending?.questions.map((question) => (
                <View key={question.id} className="gap-1 pt-1">
                  <Text className="text-base text-foreground">{question.question}</Text>
                  {question.options.map((option) => (
                    <Text
                      key={option.value ?? option.label}
                      className="text-sm text-foreground-muted"
                    >
                      {option.label}: {option.description}
                    </Text>
                  ))}
                </View>
              ))}
              {item.pending?.questions.length
                ? null
                : item.options.map((option) => (
                    <Text key={option.id} className="text-sm text-foreground-muted">
                      {item.recommended === option.id
                        ? gt("{label} (recommended)", { label: option.label })
                        : option.label}
                      {option.consequence ? `: ${option.consequence}` : ""}
                    </Text>
                  ))}
              {item.answer ? (
                <Text className="text-base text-foreground">
                  {gt("Answered: {answer}", {
                    answer:
                      item.options.find((option) => option.id === item.answer)?.label ?? item.answer,
                  })}
                  {(item.answeredByLabel ?? item.answeredBy)
                    ? ` · ${item.answeredByLabel ?? item.answeredBy}`
                    : ""}
                </Text>
              ) : null}
              {item.expiresAt ? (
                <Text className="text-sm text-foreground-muted">
                  {gt("Expires {date}", {
                    date: new Date(item.expiresAt).toLocaleString(formattingLocale),
                  })}
                </Text>
              ) : null}
            </View>
          ))
        )}
        {query.data?.truncated ? (
          <Text className="text-sm text-foreground-muted">{gt("Some decisions are not shown.")}</Text>
        ) : null}
      </View>
    </SettingsSection>
  );
}
