import {
  readDecisionRequestTarget,
  targetedHandoffItem,
  targetedHandoffRead,
  unlistedApprovalsNotice,
  type DecisionRequestTarget,
} from "@goat2/client-runtime/state/decision-inbox";
import { scopeProjectRef } from "@goat2/client-runtime/environment";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";
import {
  StackActions,
  useIsFocused,
  useNavigation,
  type StaticScreenProps,
} from "@react-navigation/native";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult, Atom } from "effect/reactivity";
import { useEffect } from "react";
import { type ScopedThreadRef } from "@goat2/contracts";
import { ScrollView, useWindowDimensions, View } from "react-native";
import { decisionInbox } from "../../state/threads";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { PerceivedLatencySkeleton } from "../../components/motion/PerceivedLatencySkeleton";
import { ScreenContent } from "../../components/ui/ScreenContent";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { AppBar } from "../../components/ui/AppBar";
import { useProject, useThreadShell } from "../../state/entities";
import { serverEnvironment } from "../../state/server";
import { useSavedRemoteConnection } from "../../state/use-remote-environment-registry";
import { PendingApprovalCard } from "../threads/PendingApprovalCard";
import { HumanHandoffCard } from "../threads/HumanHandoffCard";
import { SecretRequestCard } from "../threads/SecretRequestCard";
import { PendingUserInputBody } from "../threads/PendingUserInputBody";
import { Button } from "../../components/ui/Button";
import { DecisionDurableCard } from "./DecisionDurableCard";
import { RemoteInboxThreadRow } from "./RemoteInboxThreadRow";
import { useDecisionInboxSideChat } from "./decisionInboxSideChat";
import { useDecisionInbox, useDecisionInboxSessionState } from "./useDecisionInbox";
import { useSafeGT } from "../../i18n/safeGT";

export function DecisionsRouteScreen({
  route,
}: {
  readonly route?: StaticScreenProps<Partial<DecisionRequestTarget> | undefined>["route"];
}) {
  const gt = useSafeGT();
  const focused = useIsFocused();
  const navigation = useNavigation();
  const session = useDecisionInboxSessionState();
  return (
    <View collapsable={false} className="flex-1 bg-sheet">
      <AppBar
        title={gt("Decisions")}
        sidebar={false}
        onBack={() => (navigation.canGoBack() ? navigation.goBack() : navigation.navigate("Home"))}
      />
      {focused ? (
        <FocusedDecisionsContent
          session={session}
          isFocused={() => navigation.isFocused()}
          target={readDecisionRequestTarget(route?.params)}
        />
      ) : null}
    </View>
  );
}

function FocusedDecisionsContent(props: {
  readonly session: ReturnType<typeof useDecisionInboxSessionState>;
  readonly isFocused: () => boolean;
  readonly target?: DecisionRequestTarget | undefined;
}) {
  const gt = useSafeGT();
  const { target } = props;
  const read = targetedHandoffRead(target);
  const result = useAtomValue(
    read === undefined ? noHandoff : serverEnvironment.targetedHandoff(read),
  );
  const handoff =
    target !== undefined && result._tag === "Success"
      ? targetedHandoffItem(target, result.value.item)
      : undefined;
  const loadingHandoff = read !== undefined && result._tag === "Initial";
  const inbox = useDecisionInbox(props.session, props.isFocused, useDecisionInboxSideChat(), target, handoff);
  const {
    state,
    queue,
    current,
    position,
    paused,
    responding,
    canOperateThread,
    error,
    skip,
    retry,
    onRespond,
    onAnswerDecision,
    onChangeDecisionDraft,
    decisionDraft,
  } = inbox;
  const navigation = useNavigation();
  const selectDetail = useSelectWorkspaceDetail();
  const thread = useThreadShell(current?.ref ?? null);
  const project = useProject(
    thread ? scopeProjectRef(thread.environmentId, thread.projectId) : null,
  );
  const parentThread = useThreadShell(current?.routing.parentRef ?? null);
  const parentTitle = parentThread?.title ?? current?.routing.parentTitle;
  const connection = useSavedRemoteConnection(current?.ref.environmentId ?? null);
  const insets = useSafeAreaInsets();
  const userInput = current?.kind === "user_input" ? current.request : null;
  const partial = state.loadingRefs.length > 0 || state.errors.length > 0 || Boolean(state.overflowRefs?.length);
  if (
    read !== undefined &&
    !loadingHandoff &&
    handoff === undefined &&
    target?.originTaskId !== undefined &&
    target.originEnvironmentId !== undefined
  ) {
    return (
      <OpenOriginTask
        taskId={target.originTaskId}
        environmentId={target.originEnvironmentId}
        botId={target.originBotId}
        detail={target.originDetail}
      />
    );
  }
  return (
    <ScreenContent>
      <KeyboardAvoidingView automaticOffset behavior="padding" className="flex-1">
        <ScreenScrollView
          className="flex-1"
          contentContainerClassName="gap-4 px-4 pt-4"
          contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 24) }}
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode="on-drag"
        >
          <Text className="text-sm text-foreground-muted">
            {gt("Pending questions, approvals and decisions from threads.")}
          </Text>
          <Button
            label={gt("Decision inbox and history")}
            tone="secondary"
            onPress={() => navigation.navigate("SettingsDecisionInbox")}
          />
          {state.loadingRefs.length > 0 || loadingHandoff ? (
            <View className="gap-2">
              <Text className="text-sm text-foreground-muted">
                {current ? gt("Checking more decisions…") : gt("Loading decisions…")}
              </Text>
              {current === null ? (
                <PerceivedLatencySkeleton variant="decisions" label={gt("Loading decisions…")} />
              ) : null}
            </View>
          ) : null}
          {paused ? (
            <Text className="text-sm text-foreground-muted">
              {gt("Checking this decision before you answer.")}
            </Text>
          ) : null}
          {state.overflowRefs?.map((ref) => (
            <RemoteInboxThreadRow key={JSON.stringify([ref.environmentId, ref.threadId])} threadRef={ref}
              onOpen={() => selectDetail({ name: "Thread", params: ref })} />
          ))}
          {state.errors.filter((error) => error.code === "remote_outdated").map(({ ref }) => (
            <RemoteInboxThreadRow key={JSON.stringify([ref.environmentId, ref.threadId])} threadRef={ref} />
          ))}
          {state.errors.some((error) => error.code !== "remote_outdated") ? (
            <View className="gap-3">
              <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
                {gt("Some decisions could not be loaded.")}
              </Text>
              {state.errors.filter((error) => error.code !== "remote_outdated").map(({ ref, message }) => (
                <View key={JSON.stringify([ref.environmentId, ref.threadId])} className="gap-2">
                  <Text className="text-sm text-foreground-muted">{message}</Text>
                  <Button
                    label={gt("Go to thread")}
                    tone="secondary"
                    onPress={() => selectDetail({ name: "Thread", params: ref })}
                  />
                </View>
              ))}
              <Button label={gt("Retry")} tone="secondary" onPress={retry} />
            </View>
          ) : null}
          {state.unlistedApprovals > 0 ? (
            <Text className="text-sm text-foreground-muted">
              {unlistedApprovalsNotice(state.unlistedApprovals)}
            </Text>
          ) : null}
          {current === null && !partial && !loadingHandoff ? (
            <EmptyState
              title={gt("No pending thread requests")}
              detail={
                props.target === undefined
                  ? gt("Pending questions and approvals from connected environments will appear here.")
                  : gt("This request is no longer pending or its computer is unavailable.")
              }
            />
          ) : null}
          {current ? (
            <View key={current.id} className="gap-4">
              <Text className="text-sm text-foreground-muted">
                {partial
                  ? gt("{count} loaded", { count: queue.length })
                  : queue.length === 1
                    ? gt("1 decision waiting")
                    : gt("{count} decisions waiting", { count: queue.length })}
              </Text>
              <Text className="font-goat-bold text-sm text-foreground">
                {thread?.title ?? current.routing.threadTitle ?? String(current.ref.threadId)}
              </Text>
              {parentTitle ? (
                <Text className="text-xs text-foreground-muted">
                  {gt("Asked by an agent in {parent}", { parent: parentTitle })}
                </Text>
              ) : null}
              <Text className="text-xs text-foreground-muted">
                {gt("{environment} · {status}", {
                  environment:
                    thread?.source?.remoteMachine?.name ??
                    connection?.environmentLabel ??
                    String(current.ref.environmentId),
                  status:
                    position > 0
                      ? gt("{position} of {total}", { position, total: queue.length })
                      : gt("Checking decision"),
                })}
              </Text>
              {current.routing.routedTo === "parent" ? (
                <Text className="text-sm text-foreground-muted">
                  {parentTitle
                    ? gt("{parent} is handling this first. You can still answer.", {
                        parent: parentTitle,
                      })
                    : gt("Its parent agent is handling this first. You can still answer.")}
                </Text>
              ) : null}
              {current.routing.escalation ? (
                <Text className="text-sm text-foreground-muted">
                  {gt("Handed to you by {by}: {reason}", {
                    by: current.routing.escalation.by,
                    reason: current.routing.escalation.reason,
                  })}
                </Text>
              ) : null}
              {current.kind === "handoff" ? (
                <HumanHandoffCard
                  environmentId={current.ref.environmentId}
                  handoff={current.handoff}
                  inherited={false}
                  offline={paused}
                />
              ) : current.kind === "secret" ? (
                <SecretRequestCard
                  environmentId={current.ref.environmentId}
                  projectedItem={{ item: current.item, visibility: "local" }}
                />
              ) : current.kind === "decision" ? (
                <DecisionDurableCard
                  item={current}
                  draft={decisionDraft}
                  disabled={!canOperateThread || paused}
                  responding={responding}
                  onChange={onChangeDecisionDraft}
                  onSubmit={(answer) => void onAnswerDecision(answer)}
                />
              ) : current.kind === "approval" ? (
                <PendingApprovalCard
                  approval={current.request}
                  canOperateThread={canOperateThread}
                  respondingApprovalId={responding ? current.request.requestId : null}
                  onRespond={onRespond}
                />
              ) : userInput ? (
                <DecisionQuestionCard inbox={inbox} workspaceRoot={thread?.worktreePath ?? project?.workspaceRoot ?? null} />
              ) : null}
              {error ? (
                <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
                  {error}
                </Text>
              ) : null}
              <View className="flex-row flex-wrap gap-3">
                <Button label={gt("Skip")} tone="secondary" disabled={responding} onPress={skip} />
                <Button
                  label={gt("Go to thread")}
                  tone="secondary"
                  onPress={() => selectDetail({ name: "Thread", params: current.ref })}
                />
              </View>
              <Text className="text-xs text-foreground-muted">
                {gt("To answer with attachments, open the thread.")}
              </Text>
            </View>
          ) : null}
        </ScreenScrollView>
      </KeyboardAvoidingView>
    </ScreenContent>
  );
}

const noHandoff = Atom.make(AsyncResult.initial());

function OpenOriginTask({
  taskId,
  environmentId,
  botId,
  detail,
}: {
  readonly taskId: string;
  readonly environmentId: string;
  readonly botId: string | undefined;
  readonly detail: "external" | undefined;
}) {
  const navigation = useNavigation();
  // oxlint-disable-next-line goat/react-effect-budget -- Replace a failed exact approval route with the originating task.
  useEffect(() => {
    navigation.dispatch(
      StackActions.replace("GoatBot", {
        taskId,
        botId,
        attentionEnvironment: environmentId,
        attentionDetail: detail,
      }),
    );
  }, [navigation, taskId, botId, environmentId, detail]);
  return null;
}

function DecisionQuestionCard({ inbox, workspaceRoot, compact }: {
  readonly inbox: ReturnType<typeof useDecisionInbox>;
  readonly workspaceRoot: string | null;
  readonly compact?: boolean;
}) {
  const gt = useSafeGT();
  const { current, drafts, answers, onSelectOption, onChangeCustomAnswer, onSubmit, canOperateThread, paused, responding } = inbox;
  if (current?.kind !== "user_input") return null;
  const userInput = current.request;
  return (
    <View className="gap-3 rounded-3xl border border-border bg-card-alt p-4">
      {!compact ? <Text className="font-goat-bold text-lg text-foreground">
        {gt("Fill in the pending answers")}
      </Text> : null}
      <PendingUserInputBody
        environmentId={current.ref.environmentId}
        threadId={current.ref.threadId}
        workspaceRoot={workspaceRoot}
        pendingUserInput={userInput}
        drafts={drafts}
        disabled={!canOperateThread || paused}
        respondingUserInputId={responding ? userInput.requestId : null}
        onSelectOption={onSelectOption}
        renderCustomAnswer={(question, draft, disabled) => (
          <TextInput
            accessibilityLabel={question.question}
            value={draft?.customAnswer ?? ""}
            editable={!disabled}
            multiline={question.initialAnswer !== undefined}
            submitBehavior={
              question.initialAnswer !== undefined ? "newline" : undefined
            }
            placeholder={gt("Or type a custom answer")}
            onChangeText={(value) =>
              onChangeCustomAnswer(userInput.requestId, question.id, value)
            }
            className="min-h-14 rounded-2xl border border-input-border bg-input px-3.5 py-3 font-sans text-base text-foreground"
          />
        )}
      />
      <Button
        label={responding ? gt("Waiting for thread update…") : gt("Submit answers")}
        fullWidth
        tone={answers ? "primary" : "secondary"}
        disabled={
          !canOperateThread ||
          paused ||
          responding ||
          answers === null ||
          userInput.responseCapability === "not_resumable"
        }
        onPress={() => void onSubmit()}
      />
      {!canOperateThread && !paused ? (
        <Text className="text-xs text-foreground-muted">
          {gt("This connection cannot submit answers.")}
        </Text>
      ) : null}
    </View>
  );
}

// GoatBotScreen mounts this only for the visible conversation. A different tab gets a new session.
const visible = () => true;

export function MobileBotQuestions(ref: ScopedThreadRef) {
  const { height } = useWindowDimensions();
  const session = useDecisionInboxSessionState(decisionInbox.botQuestionsAtom(ref));
  const inbox = useDecisionInbox(session, visible);
  const { current, responding, canOperateThread, error } = inbox;
  if (current?.kind !== "decision" && current?.kind !== "user_input") return null;
  return (
    <ScrollView
      key={current.id}
      className="mx-3 mb-2 grow-0"
      style={{ maxHeight: height * 0.4 }}
      keyboardShouldPersistTaps="handled"
      nestedScrollEnabled
    >
      {current.kind === "decision" ? (
        <DecisionDurableCard
          item={current}
          draft={inbox.decisionDraft}
          disabled={!canOperateThread}
          responding={responding}
          onChange={inbox.onChangeDecisionDraft}
          onSubmit={(answer) => void inbox.onAnswerDecision(answer)}
        />
      ) : (
        <DecisionQuestionCard inbox={inbox} workspaceRoot={null} compact />
      )}
      {error ? (
        <Text accessibilityRole="alert" className="text-sm text-danger-foreground">{error}</Text>
      ) : null}
    </ScrollView>
  );
}
