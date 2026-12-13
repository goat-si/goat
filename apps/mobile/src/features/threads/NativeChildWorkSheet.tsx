import type {
  EnvironmentId,
  OrchestrationV2GetNativeChildWorkResult,
  OrchestrationV2NativeChildWork,
  ThreadId,
} from "@goat2/contracts";
import { ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { EmptyState } from "../../components/ui/EmptyState";
import { Notice } from "../../components/ui/Notice";
import { Sheet } from "../../components/ui/Sheet";
import { localizeSubagentStepLabel } from "../../components/ui/statusLabels";
import { useSafeGT } from "../../i18n/safeGT";
import { orchestrationEnvironment } from "../../state/orchestration";
import { useEnvironmentQuery } from "../../state/query";

/** Read-only view of what a provider-native subagent's children did. Mount only while open. */
export function NativeChildWorkSheet(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const query = useEnvironmentQuery<OrchestrationV2GetNativeChildWorkResult, unknown>(
    orchestrationEnvironment.nativeChildWork({
      environmentId: props.environmentId,
      input: { threadId: props.threadId },
    }),
  );
  const children = query.data?.children;
  return (
    <Sheet title={gt("Subagent work")} onClose={props.onClose}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={{
          gap: 16,
          paddingHorizontal: 20,
          paddingTop: 12,
          paddingBottom: Math.max(20, insets.bottom),
        }}
      >
        <Text className="font-sans text-xs text-foreground-secondary">
          {gt("Read only. These subagents cannot take messages.")}
        </Text>
        {query.error !== null ? (
          <Notice
            tone="danger"
            message={typeof query.error === "string" ? query.error : gt("Could not load subagent work.")}
            actionLabel={gt("Try again")}
            onAction={query.refresh}
          />
        ) : children === undefined ? (
          <View className="flex-row items-center gap-3 rounded-card border border-border bg-card px-4 py-4">
            <AppActivityIndicator size="small" />
            <Text className="font-sans text-sm text-foreground-secondary">
              {gt("Loading subagent work…")}
            </Text>
          </View>
        ) : children.length === 0 ? (
          <EmptyState
            title={gt("No subagents recorded")}
            detail={gt("The provider has no record of which subagents this call started.")}
          />
        ) : (
          children.map((child) => <NativeChild key={child.conversationId} child={child} />)
        )}
        <View className="flex-row justify-end">
          <Button
            label={gt("Refresh")}
            tone="secondary"
            disabled={query.isPending}
            onPress={query.refresh}
          />
        </View>
      </ScrollView>
    </Sheet>
  );
}

function NativeChild(props: { readonly child: OrchestrationV2NativeChildWork }) {
  const gt = useSafeGT();
  const { child } = props;
  return (
    <View className="gap-2">
      <Text className="font-goat-bold text-sm text-foreground">{child.role || gt("Subagent")}</Text>
      <Text selectable className="font-sans text-sm text-foreground-secondary">
        {child.prompt}
      </Text>
      {child.truncated ? (
        <Text className="font-sans text-xs text-foreground-secondary">
          {gt("Earlier steps are not shown.")}
        </Text>
      ) : null}
      {child.steps === null ? (
        <Text className="font-sans text-xs text-foreground-secondary">{gt("No transcript yet.")}</Text>
      ) : (
        <View className="gap-2 border-l border-border ps-3">
          {child.steps.map((step) => (
            <View key={step.index} className="gap-1">
              <Text className="font-goat-bold text-xs text-foreground-secondary">
                {localizeSubagentStepLabel(step.type, gt)}
                {step.status !== null && step.status !== "DONE"
                  ? ` · ${localizeSubagentStepLabel(step.status, gt)}`
                  : ""}
              </Text>
              {step.toolCalls.length === 0 ? null : (
                <Text selectable className="font-mono text-xs text-foreground">
                  {step.toolCalls.map((call) => `${call.name} ${call.input}`).join("\n")}
                </Text>
              )}
              {step.text === null ? null : (
                <Text selectable className="font-mono text-xs text-foreground">
                  {step.text}
                </Text>
              )}
            </View>
          ))}
        </View>
      )}
    </View>
  );
}
