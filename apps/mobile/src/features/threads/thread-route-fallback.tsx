import { StackActions, useNavigation } from "@react-navigation/native";
import { CommandId, MessageId, type EnvironmentId, type ThreadId } from "@goat2/contracts";
import { useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import { Platform, Pressable, TextInput, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppBar } from "../../components/ui/AppBar";
import { AppText as Text } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { NonBlockingSyncStrip, ThreadDetailSkeleton } from "../../components/ui/ShimmerSkeleton";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { uuidv4 } from "../../lib/uuid";
import {
  readHotShellSnapshotSync,
  scheduleHotShellComposerDraftWrite,
  updateHotShellComposerDraftAsync,
} from "../../persistence/hot-shell-store";
import { useProjects } from "../../state/entities";
import { enqueueThreadOutboxMessage } from "../../state/thread-outbox";
import { startComposerDraftOperation } from "../../state/composerDraftOperations";
import { mergeComposerDraftText } from "../../state/composerDraftText";
import { setThreadComposerError } from "../../state/thread-composer-error";
import { getComposerDraftSnapshot, setComposerDraftText, useComposerDraft } from "../../state/use-composer-drafts";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useWorkspaceBackNavigation } from "../workspace/useAndroidWorkspaceNavigation";
import { ThreadScreenFallback } from "./ThreadScreenHost";

function ThreadRouteFallbackLayout(props: {
  readonly title?: string;
  readonly hydrating?: boolean;
  readonly children: ReactNode;
}) {
  const gt = useSafeGT();
  const goBack = useWorkspaceBackNavigation();
  const { layout } = useAdaptiveWorkspaceLayout();
  const { themeVariables } = useAppearancePreferences();
  if (Platform.OS !== "android")
    return <ThreadScreenFallback hydrating={props.hydrating}>{props.children}</ThreadScreenFallback>;

  return (
    <>
      <AppBar
        title={props.title ?? gt("Thread")}
        options={{ contentStyle: { backgroundColor: themeVariables["--color-header"] } }}
        onBack={layout.usesSplitView ? undefined : goBack}
        hideBottomBorder
      />
      <ThreadScreenFallback hydrating={props.hydrating}>{props.children}</ThreadScreenFallback>
    </>
  );
}

function initialHotShellDraft(draftKey: string): string {
  const snapshot = readHotShellSnapshotSync();
  return snapshot?.composerDrafts[draftKey] ?? "";
}

async function enqueueHydratingText(environmentId: EnvironmentId, threadId: ThreadId, text: string) {
  await enqueueThreadOutboxMessage({
    environmentId,
    threadId,
    messageId: MessageId.make(uuidv4()),
    commandId: CommandId.make(uuidv4()),
    text,
    attachments: [],
    dispatchMode: "queue",
    createdAt: new Date().toISOString(),
  });
}

/**
 * Progressive non-blocking thread shell rendered immediately on tap while tail history
 * hydrates lazily: shows header, 3 layout-matched message skeletons, and an active composer
 * bound directly to the real thread composer draft store + durable thread outbox so typed
 * messages can be queued immediately or handed off cleanly once hydrated.
 */
export function ThreadHydratingShell(props: {
  readonly title?: string;
  readonly environmentId?: EnvironmentId | null;
  readonly threadId?: string | null;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const { themeVariables } = useAppearancePreferences();
  const draftKey =
    props.environmentId && props.threadId
      ? scopedThreadKey(props.environmentId, props.threadId as ThreadId)
      : null;
  const composerDraft = useComposerDraft(draftKey);
  const [editedDraftKey, setEditedDraftKey] = useState<string | null>(null);
  const [localFallbackDraft, setLocalFallbackDraft] = useState("");
  const writing = useRef(false);
  const [queueing, setQueueing] = useState(false);
  const [queuedCount, setQueuedCount] = useState(0);
  const [queueError, setQueueError] = useState<string | null>(null);
  const hasEdited = draftKey !== null && editedDraftKey === draftKey;
  const hotShellDraft =
    draftKey !== null && !hasEdited && composerDraft.text.length === 0
      ? initialHotShellDraft(draftKey)
      : "";
  const draftValue =
    draftKey !== null
      ? composerDraft.text.length > 0 || hasEdited
        ? composerDraft.text
        : hotShellDraft
      : localFallbackDraft;

  const canQueue =
    props.environmentId != null &&
    props.threadId != null &&
    draftValue.trim().length > 0 &&
    !queueing;

  const handleChangeText = (nextText: string) => {
    if (queueError !== null) {
      setQueueError(null);
    }
    if (draftKey !== null) {
      setEditedDraftKey(draftKey);
      setComposerDraftText(draftKey, nextText);
      scheduleHotShellComposerDraftWrite(draftKey, nextText);
    } else {
      setLocalFallbackDraft(nextText);
    }
  };

  const handleQueueMessage = () => {
    const trimmed = draftValue.trim();
    if (!draftKey || !props.environmentId || !props.threadId || !canQueue || writing.current) {
      return;
    }
    // Consume the submitted text before the live composer can mount or a second
    // press can reach this render. The write must never clear later keystrokes.
    writing.current = true;
    const operation = startComposerDraftOperation(draftKey);
    setEditedDraftKey(draftKey);
    setComposerDraftText(draftKey, "");
    void updateHotShellComposerDraftAsync(draftKey, "");
    setQueueing(true);
    setQueueError(null);
    return enqueueHydratingText(props.environmentId, props.threadId as ThreadId, trimmed)
      .then(() => setQueuedCount((count) => count + 1))
      .catch(() => {
        if (operation.signal.aborted) return;
        const restored = mergeComposerDraftText(getComposerDraftSnapshot(draftKey).text, draftValue);
        setComposerDraftText(draftKey, restored);
        void updateHotShellComposerDraftAsync(draftKey, restored);
        const error = gt("Could not queue message. Try again.");
        setThreadComposerError(draftKey, error);
        setQueueError(error);
      })
      .finally(() => {
        operation.finish();
        writing.current = false;
        setQueueing(false);
      });
  };

  const title = props.title ?? gt("Thread");

  return (
    <ThreadRouteFallbackLayout title={title} hydrating>
      <NativeHeaderTopInset
        className="flex-1 bg-screen"
        style={{ paddingBottom: Math.max(insets.bottom, 12) }}
      >
        {Platform.OS !== "android" ? (
          <View className="border-b border-border bg-header px-4 pb-2.5 pt-3">
            <Text className="font-goat-semibold text-base text-foreground" numberOfLines={1}>
              {title}
            </Text>
          </View>
        ) : null}
        <View className="pt-2">
          <NonBlockingSyncStrip visible label={gt("Syncing…")} />
        </View>
        <ThreadDetailSkeleton count={3} />
        <View className="px-4 pt-2">
          {queuedCount > 0 ? (
            <View
              testID="hydrating-composer-queued-notice"
              accessibilityLiveRegion="polite"
              className="mb-2 self-start rounded-full border border-border bg-grouped-card px-3 py-1"
            >
              <Text className="font-goat-medium text-xs text-foreground-muted">
                {queuedCount === 1
                  ? gt("Message queued. Sends once synced")
                  : gt("{count} messages queued. Sends once synced", { count: queuedCount })}
              </Text>
            </View>
          ) : null}
          {queueError !== null ? (
            <Text accessibilityRole="alert" className="px-1 pb-1.5 text-xs text-danger-foreground">
              {queueError}
            </Text>
          ) : null}
          <View className="flex-row items-end gap-2 rounded-card border border-composer-border bg-composer-surface px-3.5 py-2">
            <TextInput
              accessibilityLabel={gt("Message composer")}
              className="min-h-[44px] flex-1 font-sans text-sm text-foreground"
              multiline
              onChangeText={handleChangeText}
              placeholder={gt("Message…")}
              placeholderTextColor={themeVariables["--color-placeholder"]}
              value={draftValue}
            />
            {props.environmentId != null && props.threadId != null ? (
              <Pressable
                testID="hydrating-composer-send"
                accessibilityRole="button"
                accessibilityLabel={gt("Queue message")}
                accessibilityState={{ disabled: !canQueue }}
                disabled={!canQueue}
                onPress={() => void handleQueueMessage()}
                className={cn(
                  "min-h-[44px] items-center justify-center rounded-full px-3.5 py-1.5 active:opacity-80",
                  canQueue ? "bg-primary" : "bg-grouped-card opacity-50",
                )}
              >
                <Text
                  className={cn(
                    "font-goat-semibold text-xs",
                    canQueue ? "text-primary-foreground" : "text-foreground-muted",
                  )}
                >
                  {gt("Queue")}
                </Text>
              </Pressable>
            ) : null}
          </View>
        </View>
      </NativeHeaderTopInset>
    </ThreadRouteFallbackLayout>
  );
}

export function ThreadUnavailableScreen(props: {
  readonly reason?: string | null;
  readonly actionLabel: string;
  readonly onAction: () => void;
}) {
  const gt = useSafeGT();
  return (
    <ThreadRouteFallbackLayout>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={{
          flexGrow: 1,
          justifyContent: "center",
          paddingHorizontal: 24,
          paddingVertical: 32,
        }}
        className="bg-screen flex-1 android:bg-transparent"
      >
        <EmptyState
          title={gt("Thread unavailable")}
          detail={props.reason ?? gt("This thread is not available on this device right now.")}
          actionLabel={props.actionLabel}
          onAction={props.onAction}
        />
      </ScrollView>
    </ThreadRouteFallbackLayout>
  );
}

/** A thread that can't load opens a new task in its environment instead of a dead end. */
export function UnavailableThreadDraftRedirect(props: { readonly environmentId: EnvironmentId }) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const projects = useProjects();
  const openDraft = useEffectEvent(() => {
    const project = projects.find((candidate) => candidate.environmentId === props.environmentId);
    navigation.dispatch(
      StackActions.replace("Thread", {
        draft: {
          requestId: uuidv4(),
          environmentId: project?.environmentId,
          projectId: project?.id,
        },
      }),
    );
  });
  // oxlint-disable-next-line goat/react-effect-budget -- replaces this route in the navigator
  useEffect(() => {
    openDraft();
  }, []);
  return <ThreadHydratingShell title={gt("New thread")} environmentId={props.environmentId} />;
}
