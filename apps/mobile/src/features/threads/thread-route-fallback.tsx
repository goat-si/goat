import { StackActions, useNavigation } from "@react-navigation/native";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { useEffect, useEffectEvent, useState, type ReactNode } from "react";
import { Platform, TextInput, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppBar } from "../../components/ui/AppBar";
import { AppText as Text } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { NonBlockingSyncStrip, ThreadDetailSkeleton } from "../../components/ui/ShimmerSkeleton";
import { useSafeGT } from "../../i18n/safeGT";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { uuidv4 } from "../../lib/uuid";
import {
  readHotShellSnapshotSync,
  updateHotShellComposerDraftSync,
} from "../../persistence/hot-shell-store";
import { useProjects } from "../../state/entities";
import { setComposerDraftText, useComposerDraft } from "../../state/use-composer-drafts";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useWorkspaceBackNavigation } from "../workspace/useAndroidWorkspaceNavigation";
import { ThreadScreenFallback } from "./ThreadScreenHost";

function ThreadRouteFallbackLayout(props: {
  readonly title?: string;
  readonly children: ReactNode;
}) {
  const gt = useSafeGT();
  const goBack = useWorkspaceBackNavigation();
  const { layout } = useAdaptiveWorkspaceLayout();
  const { themeVariables } = useAppearancePreferences();
  if (Platform.OS !== "android")
    return <ThreadScreenFallback>{props.children}</ThreadScreenFallback>;

  return (
    <>
      <AppBar
        title={props.title ?? gt("Thread")}
        options={{ contentStyle: { backgroundColor: themeVariables["--color-header"] } }}
        onBack={layout.usesSplitView ? undefined : goBack}
        hideBottomBorder
      />
      <ThreadScreenFallback>{props.children}</ThreadScreenFallback>
    </>
  );
}

function initialHotShellDraft(draftKey: string): string {
  const snapshot = readHotShellSnapshotSync();
  return snapshot?.composerDrafts[draftKey] ?? "";
}

/**
 * Progressive non-blocking thread shell rendered immediately on tap while tail history
 * hydrates lazily: shows header, 3 layout-matched message skeletons, and an active composer
 * bound directly to the real thread composer draft store so typed text survives handoff.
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

  const handleChangeText = (nextText: string) => {
    if (draftKey !== null) {
      setEditedDraftKey(draftKey);
      setComposerDraftText(draftKey, nextText);
      updateHotShellComposerDraftSync(draftKey, nextText);
    } else {
      setLocalFallbackDraft(nextText);
    }
  };

  const title = props.title ?? gt("Thread");

  return (
    <ThreadRouteFallbackLayout title={title}>
      <View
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
          <View className="rounded-card border border-composer-border bg-composer-surface px-3.5 py-2.5">
            <TextInput
              accessibilityLabel={gt("Message composer")}
              className="font-sans text-sm text-foreground"
              multiline
              onChangeText={handleChangeText}
              placeholder={gt("Message…")}
              placeholderTextColor={themeVariables["--color-placeholder"]}
              value={draftValue}
            />
          </View>
        </View>
      </View>
    </ThreadRouteFallbackLayout>
  );
}

export function ThreadUnavailableScreen(props: {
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
          detail={gt("This thread is not available on this device right now.")}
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
