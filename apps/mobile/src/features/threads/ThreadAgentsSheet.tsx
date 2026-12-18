import { useAtomValue } from "@effect/atom-react";
import {
  deriveWorkflowGroups,
  projectedSubagentsToRuntime,
} from "@goat2/client-runtime/state/subagentRuntime";
import type { ThreadTurnSubagents } from "@goat2/client-runtime/state/thread-subagents";
import {
  isOrchestrationV2WorkActive,
  type EnvironmentId,
  type OrchestrationV2Subagent,
  type ThreadId,
} from "@goat2/contracts";
import { deriveSubagentElapsedMs, formatDuration } from "@goat2/client/orchestration-timing";
import { LegendList } from "@legendapp/list/react-native";
import { StackActions, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import * as DateTime from "effect/DateTime";
import { Atom } from "effect/reactivity";
import * as Haptics from "expo-haptics";
import { useMemo } from "react";
import { Platform, Pressable, View } from "react-native";
import { ScreenStack } from "react-native-screens";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AndroidSheetHeader } from "../../components/ui/AndroidScreenHeader";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useThreadContextHosts } from "../../lib/useThreadContextHosts";
import { environmentThreadDetails } from "../../state/threads";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { NativeStackScreenOptions, nativeHeaderScrollEdgeEffects } from "../../native/StackHeader";
import { NativeHeader, NativeScreen } from "../../native/ThemedScreenStack";
import {
  SubagentRow,
  useSubagentProviders,
  type SubagentProviderList,
} from "./SubagentRow";
import { useVisibleSecondClock } from "./use-visible-second-clock";
import { SubagentStopButton } from "./SubagentStopButton";
import { ThreadWorkflowGroup } from "./ThreadWorkflowGroup";
import { resolveSubagentOpenTarget, type SubagentOpenTarget } from "./threadAgentsPresentation";
import { ScreenContent } from "../../components/ui/ScreenContent";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";

import { useOpenThreadInspector } from "./thread-inspector-navigation";

const HEADER_SCROLL_EDGE_EFFECTS = nativeHeaderScrollEdgeEffects(Platform.OS, Platform.Version);

type AgentsTarget = { readonly environmentId: EnvironmentId; readonly threadId: ThreadId };

const EMPTY_TURN_SUBAGENTS_ATOM = Atom.make<ThreadTurnSubagents | null>(null).pipe(
  Atom.withLabel("mobile-thread-turn-subagents:empty"),
);

export function useThreadTurnSubagents(target: AgentsTarget | null): ThreadTurnSubagents | null {
  return useAtomValue(
    target === null
      ? EMPTY_TURN_SUBAGENTS_ATOM
      : environmentThreadDetails.turnSubagentsAtom(target),
  );
}

export function ThreadAgentsSheet({ route }: StaticScreenProps<AgentsTarget>) {
  const gt = useSafeGT();
  const { layout } = useAdaptiveWorkspaceLayout();
  const target = route.params;
  const navigation = useNavigation();
  const openInspector = useOpenThreadInspector();
  const insets = useSafeAreaInsets();
  const turn = useThreadTurnSubagents(target);
  const subagents = turn?.subagents ?? [];
  const hasLiveAgent = (turn?.liveCount ?? 0) > 0;
  const providers = useSubagentProviders(target.environmentId);
  const hosts = useThreadContextHosts(
    subagents.some((subagent) => subagent.remote !== undefined) ? target.environmentId : null,
  );
  const workflowGroups = useMemo(
    () =>
      new Map(
        deriveWorkflowGroups(projectedSubagentsToRuntime(subagents)).map((group) => [
          group.workflow.id,
          group,
        ]),
      ),
    [subagents],
  );

  const openChildThread = (open: SubagentOpenTarget) => {
    void Haptics.selectionAsync();
    if (
      openInspector(target, {
        type: "thread",
        environmentId: open.environmentId,
        threadId: open.threadId,
      })
    )
      return;
    // Replace this leaf sheet so the child enters the workspace stack expected by Home's Back button.
    navigation.dispatch(
      StackActions.replace("Thread", {
        environmentId: open.environmentId,
        threadId: open.threadId,
      }),
    );
  };

  const rowInputs = useMemo(
    () => ({ providers, hosts, hasLiveAgent, workflowGroups }),
    [providers, hosts, hasLiveAgent, workflowGroups],
  );

  const content = (
    /* oxlint-disable-next-line goat/require-registered-list-scroll -- Sheet content; sheets sit outside workspace columns and keep their own header handling. */
    <LegendList
      data={subagents}
      keyExtractor={(subagent) => subagent.id}
      extraData={rowInputs}
      estimatedItemSize={76}
      nestedScrollEnabled
      style={{ flex: 1 }}
      // UIKit must inset content beneath the floating translucent iOS header.
      contentInsetAdjustmentBehavior={Platform.OS === "ios" ? "automatic" : "never"}
      contentContainerStyle={{
        paddingHorizontal: 20,
        paddingBottom: Math.max(insets.bottom, 16) + 8,
      }}
      ListEmptyComponent={
        <Text className="pt-6 text-center text-sm text-foreground-muted">
          {gt("No agents in this turn.")}
        </Text>
      }
      renderItem={({ item: subagent }) => {
        const group = workflowGroups.get(subagent.id);
        return group === undefined ? (
          <View className="border-b border-border">
            <AgentRow
              subagent={subagent}
              environmentId={target.environmentId}
              providers={providers}
              resolveHost={(host) => hosts.resolve(host)}
              tickSeconds={hasLiveAgent}
              onOpen={openChildThread}
            />
          </View>
        ) : (
          <ThreadWorkflowGroup
            environmentId={target.environmentId}
            subagent={subagent}
            group={group}
            onOpen={(threadId) =>
              openChildThread({ environmentId: target.environmentId, threadId })
            }
          />
        );
      }}
    />
  );

  if (Platform.OS === "ios") {
    // Plain formSheets lack stack headers; host one in a nested native stack.
    return (
      <View collapsable={false} className="flex-1 bg-sheet">
        <ScreenStack style={{ flex: 1 }}>
          <NativeScreen
            activityState={2}
            enabled
            isNativeStack
            screenId="thread-agents-sheet-native"
            scrollEdgeEffects={HEADER_SCROLL_EDGE_EFFECTS}
            className="flex-1 bg-sheet"
          >
            {content}
            <NativeHeader
              backgroundColor={NATIVE_LIQUID_GLASS_SUPPORTED ? "rgba(0,0,0,0)" : undefined}
              backgroundColorClassName={NATIVE_LIQUID_GLASS_SUPPORTED ? undefined : "bg-sheet-solid"}
              tintColorClassName="accent-foreground"
              headerRightBarButtonItems={[
                {
                  type: "button",
                  icon: { name: "xmark", type: "sfSymbol" },
                  accessibilityLabel: gt("Close agents"),
                  identifier: "thread-agents-close",
                  onPress: () => navigation.goBack(),
                },
              ]}
              hideBackButton
              hideShadow={!NATIVE_LIQUID_GLASS_SUPPORTED}
              title={gt("Agents")}
              titleColorClassName="accent-foreground"
              titleFontSize={18}
              titleFontWeight="600"
              translucent={NATIVE_LIQUID_GLASS_SUPPORTED}
            />
          </NativeScreen>
        </ScreenStack>
      </View>
    );
  }

  return (
    <View collapsable={false} className="flex-1 bg-sheet">
      <NativeStackScreenOptions options={{ sheetCornerRadius: 28 }} />
      <AndroidSheetHeader title={gt("Agents")} onBack={() => navigation.goBack()} />
      <ScreenContent insetHorizontal={layout.usesSplitView}>{content}</ScreenContent>
    </View>
  );
}

function AgentRow(props: {
  readonly environmentId: EnvironmentId;
  readonly subagent: OrchestrationV2Subagent;
  readonly providers: SubagentProviderList;
  readonly resolveHost: (host: string) => EnvironmentId | undefined;
  readonly tickSeconds: boolean;
  readonly onOpen: (open: SubagentOpenTarget) => void;
}) {
  const gt = useSafeGT();
  const { subagent } = props;
  const open = resolveSubagentOpenTarget(subagent, props.environmentId, props.resolveHost);

  const row = (
    <View className="py-3.5">
      <SubagentRow
        environmentId={props.environmentId}
        subagent={subagent}
        providers={props.providers}
        openable={open !== null}
        elapsed={<AgentElapsed subagent={subagent} tickSeconds={props.tickSeconds} />}
      />
    </View>
  );

  const content =
    open === null ? (
      <View
        accessible
        className="min-w-0 flex-1"
        accessibilityHint={
          subagent.remote === undefined
            ? gt("Provider-managed agent. Its work appears in the transcript.")
            : gt("Runs on {host}. Connect to it to open this agent's thread.", {
                host: subagent.remote.host,
              })
        }
      >
        {row}
      </View>
    ) : (
      <Pressable
        accessibilityRole="link"
        accessibilityHint={gt("Opens this agent's thread")}
        onPress={() => props.onOpen(open)}
        className="min-w-0 flex-1 active:opacity-70"
      >
        {row}
      </Pressable>
    );

  return (
    <View className="flex-row items-center">
      {content}
      <SubagentStopButton environmentId={props.environmentId} subagent={subagent} />
    </View>
  );
}

function AgentElapsed(props: {
  readonly subagent: OrchestrationV2Subagent;
  readonly tickSeconds: boolean;
}) {
  const elapsed = useSubagentElapsed(props.subagent, props.tickSeconds);
  return elapsed === null ? null : (
    <Text className="shrink-0 text-xs tabular-nums text-foreground-muted">{elapsed}</Text>
  );
}

function useSubagentElapsed(
  subagent: Pick<OrchestrationV2Subagent, "status" | "startedAt" | "completedAt">,
  tickSeconds: boolean,
): string | null {
  const running = isOrchestrationV2WorkActive(subagent.status);
  const nowMs = useVisibleSecondClock(tickSeconds && running);
  const elapsedMs = deriveSubagentElapsedMs(
    {
      status: subagent.status,
      startedAt: subagent.startedAt === null ? null : DateTime.formatIso(subagent.startedAt),
      completedAt: subagent.completedAt === null ? null : DateTime.formatIso(subagent.completedAt),
    },
    nowMs,
  );
  return elapsedMs === null || elapsedMs === 0 ? null : formatDuration(elapsedMs);
}
