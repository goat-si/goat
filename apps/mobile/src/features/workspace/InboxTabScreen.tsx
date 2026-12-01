import { scopeProjectRef } from "@goat/client-runtime/environment";
import { useIsFocused, useNavigation } from "@react-navigation/native";
import * as Haptics from "expo-haptics";
import { useState } from "react";
import { Platform, Pressable, ScrollView, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useProject, useThreadShell } from "../../state/entities";
import { useSavedRemoteConnection } from "../../state/use-remote-environment-registry";
import { DecisionDurableCard } from "../decisions/DecisionDurableCard";
import { useDecisionInboxSideChat } from "../decisions/decisionInboxSideChat";
import { useDecisionInbox, useDecisionInboxSessionState } from "../decisions/useDecisionInbox";
import {
  dismissMobileDemoInboxItem,
  useMobilePreviewDemoState,
  type DemoInboxItem,
} from "../showcase/mobilePreviewDemo";
import { HumanHandoffCard } from "../threads/HumanHandoffCard";
import { PendingApprovalCard } from "../threads/PendingApprovalCard";
import { PendingUserInputBody } from "../threads/PendingUserInputBody";
import { AccountAvatarButton } from "./AccountMenuPopover";
import { useSelectWorkspaceDetail } from "./useSelectWorkspaceDetail";
import { WorkspaceBotGlyph } from "./WorkspaceBotGlyph";
import { museDockBottomClearance } from "./WorkspaceMuseDock";

function DemoInboxCard(props: {
  readonly item: DemoInboxItem;
  readonly onAction: (id: string) => void;
}) {
  const { item } = props;
  const [selectedOption, setSelectedOption] = useState(
    item.options?.find((opt) => opt.recommended)?.label ?? item.options?.[0]?.label ?? "",
  );
  const [codeValue, setCodeValue] = useState("");

  const handleAction = () => {
    if (Platform.OS === "ios") {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
    }
    props.onAction(item.id);
  };

  return (
    <View className="gap-3 rounded-[20px] border border-border bg-card p-4">
      <View className="flex-row items-center gap-2">
        <View className="size-2 rounded-full bg-focus" />
        <WorkspaceBotGlyph shape={item.botShape} color={item.botColor} size={20} />
        <Text numberOfLines={1} className="min-w-0 flex-1 text-[13px] text-foreground-muted">
          {item.botName} · {item.machineName}
        </Text>
        <Text className="text-xs text-foreground-muted">{item.ageLabel}</Text>
      </View>

      <Text className="font-goat-bold text-[18px] leading-[23px] text-foreground">
        {item.title}
      </Text>

      {item.kind === "approval" ? (
        <>
          <Text className="text-[13px] text-foreground-muted">{item.detail}</Text>
          <View className="flex-row flex-wrap gap-2 pt-1">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Allow once"
              onPress={handleAction}
              className="min-h-[40px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-bold text-[14px] text-primary-foreground">Allow once</Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Allow session"
              onPress={handleAction}
              className="min-h-[40px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">Allow session</Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Decline"
              onPress={handleAction}
              className="min-h-[40px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">Decline</Text>
            </Pressable>
          </View>
        </>
      ) : item.kind === "question" ? (
        <>
          <View className="gap-2">
            {(item.options ?? []).map((option) => {
              const selected = selectedOption === option.label;
              return (
                <Pressable
                  key={option.label}
                  accessibilityRole="radio"
                  accessibilityState={{ selected }}
                  onPress={() => setSelectedOption(option.label)}
                  className={
                    selected
                      ? "min-h-[46px] flex-row items-center justify-between rounded-[14px] border border-primary bg-screen px-3.5 py-2.5"
                      : "min-h-[46px] flex-row items-center justify-between rounded-[14px] border border-border bg-screen px-3.5 py-2.5"
                  }
                >
                  <Text className="font-goat-medium text-[15px] text-foreground">
                    {option.label}
                  </Text>
                  {option.recommended ? (
                    <Text className="text-xs text-foreground-muted">Recommended</Text>
                  ) : null}
                </Pressable>
              );
            })}
          </View>
          <View className="flex-row items-center gap-2 pt-1">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Submit answers"
              onPress={handleAction}
              className="min-h-[42px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-bold text-[14px] text-primary-foreground">
                Submit answers
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Open thread"
              onPress={handleAction}
              className="min-h-[42px] items-center justify-center rounded-full bg-grouped-card px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-medium text-[14px] text-foreground">Open thread</Text>
            </Pressable>
          </View>
        </>
      ) : (
        <>
          <Text className="text-[14px] leading-5 text-foreground-muted">{item.detail}</Text>
          <View className="flex-row items-center gap-2 pt-1">
            <TextInput
              accessibilityLabel="6-digit sign-in code"
              value={codeValue}
              onChangeText={setCodeValue}
              keyboardType="number-pad"
              maxLength={6}
              placeholder="000 000"
              secureTextEntry
              className="min-h-[44px] flex-1 rounded-2xl border border-input-border bg-input px-3.5 font-sans text-base text-foreground"
            />
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Send code securely"
              onPress={handleAction}
              className="min-h-[44px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-bold text-[14px] text-primary-foreground">Send</Text>
            </Pressable>
          </View>
        </>
      )}
    </View>
  );
}

/**
 * GOAT 2 Inbox Tab (Part 9 boards C0 / 32JK-2 and E2 / 32YR-0):
 * Phone's superpower — one-tap Approve/Deny/Answer for commands, questions, decisions,
 * CUA/app permissions, and sign-in codes from every paired machine.
 */
export function InboxTabScreen(props: { readonly onOpenAccountMenu: () => void }) {
  const focused = useIsFocused();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const selectDetail = useSelectWorkspaceDetail();
  const session = useDecisionInboxSessionState();
  const demo = useMobilePreviewDemoState();

  const {
    state,
    queue,
    current,
    position,
    paused,
    responding,
    drafts,
    answers,
    canOperateThread,
    error,
    skip,
    retry,
    onRespond,
    onSubmit,
    onAnswerDecision,
    onChangeDecisionDraft,
    decisionDraft,
    onSelectOption,
    onChangeCustomAnswer,
  } = useDecisionInbox(session, () => focused, useDecisionInboxSideChat());

  const thread = useThreadShell(current?.ref ?? null);
  const project = useProject(
    thread ? scopeProjectRef(thread.environmentId, thread.projectId) : null,
  );
  const connection = useSavedRemoteConnection(current?.ref.environmentId ?? null);

  const bottomClearance = museDockBottomClearance({
    bottomInset: insets.bottom,
    showsComposer: false,
  });

  const pendingCount = demo.enabled ? demo.inbox.length : queue.length;
  const userInput = current?.kind === "user_input" ? current.request : null;
  const accountInitial = demo.enabled ? demo.accountName : "G";

  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top }}>
      {/* Top Bar (Board C0: left Account button, centered Inbox title, right history button) */}
      <View className="flex-row items-center justify-between px-4 pt-2 pb-2">
        <AccountAvatarButton label={accountInitial} onPress={props.onOpenAccountMenu} />
        <Text className="font-goat-bold text-[17px] text-foreground">Inbox</Text>
        <GlassSurface style={{ width: 38, height: 38, borderRadius: 19 }}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Decision history"
            onPress={() => navigation.navigate("SettingsDecisionInbox")}
            className="flex-1 items-center justify-center active:opacity-75"
          >
            <SymbolView name="clock" size={18} tintColorClassName="accent-icon" />
          </Pressable>
        </GlassSurface>
      </View>

      <KeyboardAvoidingView automaticOffset behavior="padding" className="flex-1">
        {pendingCount === 0 && !state.loadingRefs.length && state.errors.length === 0 ? (
          /* Empty State (Board E2 / 32YR-0: "Nothing needs you") */
          <View
            className="flex-1 items-center justify-center px-10"
            style={{ paddingBottom: bottomClearance }}
          >
            <View className="mb-3 items-center justify-center">
              <SymbolView name="tray" size={36} tintColorClassName="accent-icon-muted" />
            </View>
            <Text className="text-center font-goat-bold text-[17px] text-foreground">
              Nothing needs you
            </Text>
            <Text className="mt-1.5 text-center text-[14px] leading-5 text-foreground-muted">
              Approvals, questions and sign-in codes from every machine land here.
            </Text>
          </View>
        ) : (
          <ScrollView
            className="flex-1"
            contentContainerStyle={{
              paddingHorizontal: 16,
              paddingTop: 6,
              paddingBottom: bottomClearance,
              gap: 14,
            }}
            keyboardShouldPersistTaps="handled"
            keyboardDismissMode="on-drag"
          >
            {pendingCount > 0 ? (
              <Text className="px-1 font-goat-medium text-[13px] text-foreground-muted">
                {pendingCount} need you
              </Text>
            ) : null}

            {demo.enabled ? (
              demo.inbox.map((item) => (
                <DemoInboxCard
                  key={item.id}
                  item={item}
                  onAction={dismissMobileDemoInboxItem}
                />
              ))
            ) : (
              <>
                {state.loadingRefs.length > 0 ? (
                  <Text className="text-sm text-foreground-muted">
                    {current ? "Checking more requests…" : "Loading requests…"}
                  </Text>
                ) : null}

                {state.errors.length > 0 ? (
                  <View className="gap-2 rounded-[20px] border border-border bg-card p-4">
                    <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
                      Some machines could not be reached.
                    </Text>
                    {state.errors.map(({ ref, message }) => (
                      <Text
                        key={JSON.stringify([ref.environmentId, ref.threadId])}
                        className="text-xs text-foreground-muted"
                      >
                        {message}
                      </Text>
                    ))}
                    <Button label="Retry" tone="secondary" onPress={retry} />
                  </View>
                ) : null}

                {current ? (
                  <View className="gap-3">
                    <View className="flex-row items-center gap-2 px-1">
                      <View className="size-2 rounded-full bg-focus" />
                      <WorkspaceBotGlyph shape="goat" size={18} />
                      <Text
                        numberOfLines={1}
                        className="min-w-0 flex-1 text-xs font-medium text-foreground-muted"
                      >
                        {thread?.title ?? current.routing.threadTitle ?? "GOAT"} ·{" "}
                        {connection?.environmentLabel ?? String(current.ref.environmentId)}
                      </Text>
                      {position > 0 ? (
                        <Text className="text-xs text-foreground-muted">
                          {position} of {queue.length}
                        </Text>
                      ) : null}
                    </View>

                    {current.kind === "handoff" ? (
                      <HumanHandoffCard
                        environmentId={current.ref.environmentId}
                        handoff={current.handoff}
                        inherited={false}
                        offline={paused}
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
                      <View className="gap-3 rounded-[20px] border border-border bg-card p-4">
                        <Text className="font-goat-bold text-lg text-foreground">
                          Answer to continue
                        </Text>
                        <PendingUserInputBody
                          environmentId={current.ref.environmentId}
                          threadId={current.ref.threadId}
                          workspaceRoot={thread?.worktreePath ?? project?.workspaceRoot ?? null}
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
                              placeholder="Or type a custom answer"
                              onChangeText={(value) =>
                                onChangeCustomAnswer(userInput.requestId, question.id, value)
                              }
                              className="min-h-[54px] rounded-2xl border border-input-border bg-input px-3.5 py-3 font-sans text-base text-foreground"
                            />
                          )}
                        />
                        <Button
                          label={responding ? "Waiting for thread update…" : "Submit answers"}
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
                      </View>
                    ) : null}

                    {error ? (
                      <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
                        {error}
                      </Text>
                    ) : null}

                    <View className="flex-row items-center gap-2">
                      {queue.length > 1 ? (
                        <Button label="Next" tone="secondary" disabled={responding} onPress={skip} />
                      ) : null}
                      <Button
                        label="Open thread"
                        tone="secondary"
                        onPress={() => selectDetail({ name: "Thread", params: current.ref })}
                      />
                    </View>
                  </View>
                ) : null}
              </>
            )}
          </ScrollView>
        )}
      </KeyboardAvoidingView>
    </View>
  );
}
