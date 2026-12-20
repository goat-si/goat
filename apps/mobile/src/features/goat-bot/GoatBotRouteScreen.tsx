import { mainBotChat } from "./mobilePoolOwner";
import { mobileBotHasOneOpenChat } from "./mobileBotChatTabs";
import { MobileBotTemplateRetry } from "./MobileBotTemplateRetry";
import { useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { BotId, ChannelTaskId, EnvironmentId, MAIN_BOT_ID, RunId, ThreadId } from "@goat2/contracts";
import { decodeBotAttentionRequest, goatBotName, goatBotRefusedText } from "@goat2/client-runtime/goatBot";
import {
  useIsFocused,
  useNavigation,
  useNavigationState,
  useRoute,
  type NavigationState,
  type StaticScreenProps,
} from "@react-navigation/native";
import { lazy, Suspense, useEffect, useMemo } from "react";
import { BackHandler, Platform, Pressable, Text, View } from "react-native";
import { dismissAndroidKeyboardIfVisible } from "../../lib/android-keyboard-back";
import { returnToAndroidWorkspaceList } from "../../lib/android-workspace-navigation";
import { goatBotSettingsOwnedByRoute } from "./goatBotSettingsSession";
import { useGoatBotPresentedSettingsOwner } from "./useGoatBotSettingsSheet";
export { preloadNativeChatFeed } from "./nativeChatFeedLoader";
import { useSafeGT } from "../../i18n/safeGT";
import { PerceivedLatencySkeleton } from "../../components/motion/PerceivedLatencySkeleton";
import { useAppActive, useAppForeground } from "../../lib/appState";
import { useThreadShell } from "../../state/entities";
import { environmentThreadDetails, threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";
import { useMobileBotPreview } from "./useMobileBotPreview";
import { useMobileGoatBotMember } from "./useMobileBotRoster";
import { useMobileBotManage } from "./useMobileBotManage";
import { MobileGoatBotAlertTask } from "./mobileGoatBotAlertRoute";
import { BotDraftContext, useBotDraftRoute } from "./useBotDraftRecovery";
import { GoatBotScreen } from "./GoatBotScreen";
import {
  recordGoatBotLocalRead,
  useGoatBotLocalRead,
  useGoatBotVisitSnapshot,
} from "./useGoatBotVisitSnapshot";
import type { GoatBotScreenProps } from "./goatBotScreenProps";

const MobileBotApprovals = lazy(() => import("./MobileBotApprovals"));
function BotApprovalCards(props: React.ComponentProps<typeof MobileBotApprovals>) {
  return (
    <Suspense fallback={null}>
      <MobileBotApprovals {...props} />
    </Suspense>
  );
}

/**
 * The longest a chat whose history has not arrived keeps idle route warmups parked. A stalled
 * stream must not leave later routes cold for the rest of the visit.
 */
export const OPENING_CHAT_PRELOAD_HOLD_MAX_MS = 4_000;

/**
 * Whether exactly the settings sheet the chat's model control pushes (useGoatBotSettingsSheet) sits
 * straight over this route, with at most the one model list that sheet opens above it. A thread,
 * another bot screen, a second sheet or any other route makes it false, and the top of the stack
 * (its index) must be the last of them.
 */
function goatBotSheetDirectlyAbove(state: Pick<NavigationState, "routes" | "index">, routeKey: string): boolean {
  const at = state.routes.findIndex((entry) => entry.key === routeKey);
  if (at < 0) return false;
  const above = state.routes.slice(at + 1).map((entry) => entry.name);
  return state.index === at + above.length && above[0] === "ThreadSettingsSheet" &&
    (above.length === 1 || (above.length === 2 && above[1] === "ThreadModelPicker"));
}

// A route without a conversation has no history on its way.
const NO_HISTORY_STATUS = Atom.make<string>("live").pipe(
  Atom.withLabel("goat-bot-route-history-status:none"),
);
const NO_HISTORY_ERROR = Atom.make<unknown>(null).pipe(
  Atom.withLabel("goat-bot-route-history-error:none"),
);

/**
 * Parks idle route warmups (the Thread route, the Notes group) while the shown chat's history is
 * on its way, so its snapshot and the first touch do not queue behind a route module graph.
 * Reads the same thread state the chat preview already subscribes to: no extra request.
 */
function useParkRouteWarmupsWhileHistoryArrives(
  ref: ReturnType<typeof scopeThreadRef> | null,
  showing: boolean,
  holdRouteWarmups: (() => () => void) | undefined,
) {
  // Read nothing where no hold could apply (off screen, background, offline, ambiguous chat, no
  // hold from the shell). The chat preview keeps its own subscription either way.
  const watched = showing && holdRouteWarmups !== undefined ? ref : null;
  const status = useAtomValue(watched === null ? NO_HISTORY_STATUS : environmentThreadDetails.statusAtom(watched));
  const error = useAtomValue(watched === null ? NO_HISTORY_ERROR : environmentThreadDetails.errorAtom(watched));
  // Keyed by the conversation, so moving to another arriving chat takes a fresh hold and bound.
  const arriving =
    watched !== null && error === null && (status === "empty" || status === "synchronizing")
      ? `${watched.environmentId}\u0000${watched.threadId}`
      : null;
  // oxlint-disable-next-line goat/react-effect-budget -- Hold speculative module work until the opened chat's history settles, bounded.
  useEffect(() => {
    if (arriving === null || holdRouteWarmups === undefined) return;
    const release = holdRouteWarmups();
    const bounded = setTimeout(release, OPENING_CHAT_PRELOAD_HOLD_MAX_MS);
    return () => {
      clearTimeout(bounded);
      release();
    };
  }, [arriving, holdRouteWarmups]);
}

export function GoatBotRouteScreen({
  route,
  questionCards,
  holdRouteWarmups,
}: StaticScreenProps<{
  taskId?: string;
  botId?: string;
  rosterEnvironmentId?: string;
  taskTitle?: string;
  attentionRequest?: string;
  attentionNative?: string;
  attentionGeneration?: string;
  attentionEnvironment?: string;
  attentionDetail?: "external";
}> & Pick<GoatBotScreenProps, "questionCards"> & {
  /** Parks the app's idle route warmups; the shell passes it so this feature imports no shell code. */
  readonly holdRouteWarmups?: () => () => void;
}) {
  const focused = useIsFocused();
  const navigation = useNavigation();
  const routeKey = useRoute().key;
  const sheetAbove = useNavigationState((state) => goatBotSheetDirectlyAbove(state, routeKey));
  const sheetOwner = useGoatBotPresentedSettingsOwner();
  // oxlint-disable-next-line goat/react-effect-budget -- Handle Android hardware Back on live chat, member fallback views, and cold deep links.
  useEffect(() => {
    if (Platform.OS !== "android" || !focused) return;
    const subscription = BackHandler.addEventListener("hardwareBackPress", () => {
      if (dismissAndroidKeyboardIfVisible()) return true;
      return returnToAndroidWorkspaceList(navigation as never);
    });
    return () => subscription.remove();
  }, [focused, navigation]);
  const active = useAppActive();
  const foreground = useAppForeground();
  // A reply that arrives while the app is inactive (the app switcher, Control Center) or in the
  // background has not been seen, and no visit is written then. Only the background ends the
  // visit: a moment of inactivity keeps its unread boundary.
  const seen = focused && active;
  const { botRef: saved, environments, poolRoute } = useMobileGoatBotHomeMode();
  const botId = route.params?.botId;
  const { member, main, listedBots, missing, refusedBy, retryMember, directRoster } =
    useMobileGoatBotMember(botId, route.params?.rosterEnvironmentId, { keepMainChat: true });
  const gt = useSafeGT();
  const taskId = route.params?.taskId;
  const recovery = useBotDraftRoute(
    JSON.stringify([botId, taskId, route.params?.rosterEnvironmentId]),
    botId !== undefined && refusedBy != null,
  );
  const mainChat = !taskId && botId === undefined;
  const botRef = useMemo(() => mainBotChat(poolRoute, saved, main), [poolRoute, saved, main]);
  const memberChat = useMemo(
    () => !taskId && member !== null && member.state !== "deleted"
      ? { environmentId: member.environmentId, threadId: member.sessionThreadId }
      : null,
    [taskId, member],
  );
  const manage = useMobileBotManage(member?.environmentId ?? null, goatBotName(main));
  const environmentId = botRef?.environmentId;
  // The model sheet is a translucent form sheet, so the conversation can stay drawn behind it. The
  // route hands the session the owner of a sheet straight above it that this route presented, in the
  // foreground; the session keeps the chat drawn only while that owner is its live conversation's.
  // Covered, the chat is not focused: reads, visits, presence, sending, keyboard and voice wait.
  const coveringOwner =
    !focused && sheetAbove && foreground && sheetOwner !== null && goatBotSettingsOwnedByRoute(sheetOwner, routeKey)
      ? sheetOwner
      : null;
  const ownSheet = useMemo(() => ({ routeKey, coveringOwner }), [routeKey, coveringOwner]);
  // Visit only the conversation shown by this route.
  const chat = mainChat ? botRef : memberChat;
  const chatPreview = useMobileBotPreview(chat, poolRoute !== undefined, poolRoute?.owner);
  const unreadAt = chatPreview?.unread ? chatPreview.at : null;
  const ref = useMemo(() => chat ? scopeThreadRef(chat.environmentId, chat.threadId) : null, [chat]);
  const shell = useThreadShell(ref);
  const conversation = chat ? `${chat.environmentId}:${chat.threadId}` : null;
  const serverTracksVisits = shell?.lastVisitedAt !== undefined;
  const newestAt = chatPreview?.at ?? null;
  const localRead = useGoatBotLocalRead(conversation);
  // Where the person had read up to when they opened the chat, taken before the visit moves it.
  const readSnapshot = useGoatBotVisitSnapshot({
    // The visit and its "New" boundary last through the chat's own sheet; nothing is read under it.
    focused: (focused || coveringOwner !== null) && foreground && chat !== null,
    reading: seen,
    conversation,
    loaded: shell !== null && chatPreview !== null,
    lastVisitedAt: serverTracksVisits ? (shell?.lastVisitedAt ?? null) : localRead,
    newestAt,
  });
  const visit = useAtomCommand(threadEnvironment.visit, { reportFailure: false });
  const sendQueued = useAtomCommand(threadEnvironment.resumeThreadQueue, { label: "send queued bot message", reportFailure: false });
  const interrupt = useAtomCommand(threadEnvironment.interruptTurn, "bot turn stop");
  const chatEnvironmentId = chat?.environmentId;
  const chatThreadId = chat?.threadId;
  // A visit waits for the computer; it is written once the computer is back if the chat is still seen.
  const chatConnected =
    environments.find((entry) => entry.environmentId === chatEnvironmentId)?.connected === true;
  const shownBot = mainChat ? main : member;
  useParkRouteWarmupsWhileHistoryArrives(
    ref,
    focused && foreground && chatConnected && (shownBot === null || mobileBotHasOneOpenChat(shownBot)),
    holdRouteWarmups,
  );
  // A member's chat marks its own conversation read, as the main chat does, so its roster row and
  // waiting count follow what the person has seen.
  // oxlint-disable-next-line goat/react-effect-budget -- Persist the visit while the conversation is visible.
  useEffect(() => {
    if (!seen || !chatEnvironmentId || !chatThreadId || !readSnapshot) return;
    if (!serverTracksVisits) {
      if (conversation !== null && newestAt !== null)
        recordGoatBotLocalRead(conversation, newestAt);
    } else if (unreadAt) {
      if (!chatConnected) return;
      void visit({
        environmentId: chatEnvironmentId,
        input: { threadId: chatThreadId, visitedAt: unreadAt },
      });
    }
  }, [
    seen,
    chatConnected,
    chatEnvironmentId,
    chatThreadId,
    unreadAt,
    readSnapshot,
    visit,
    serverTracksVisits,
    conversation,
    newestAt,
  ]);
  const attentionEnvironment = route.params?.attentionEnvironment;
  const attentionRequest = route.params?.attentionRequest;
  const request = decodeBotAttentionRequest(route.params?.attentionNative);
  const generation = Number(route.params?.attentionGeneration);
  if (
    taskId !== undefined &&
    attentionEnvironment !== undefined &&
    (route.params?.attentionDetail === "external" ||
      request !== undefined ||
      attentionEnvironment !== (member?.environmentId ?? environmentId) ||
      (botId !== undefined && member === null))
  ) {
    return (
      <MobileGoatBotAlertTask
        target={{
          environmentId: EnvironmentId.make(attentionEnvironment),
          botId: BotId.make(botId ?? MAIN_BOT_ID),
          taskId: ChannelTaskId.make(taskId),
          ...(attentionRequest === undefined ? {} : { requestId: attentionRequest }),
          ...(request === undefined ? {} : { request }),
          ...(Number.isSafeInteger(generation) && generation >= 0 ? { generation } : {}),
        }}
      />
    );
  }
  // A named member never falls back to the main bot's conversation.
  if (botId !== undefined && member === null)
    return (
      <View className="flex-1 items-center justify-center gap-3 bg-screen px-6">
        {!missing && !refusedBy && !retryMember ? <PerceivedLatencySkeleton variant="conversation-compact" className="max-w-[320px]" /> : null}
        <Text className="text-center text-foreground-muted">
          {refusedBy ? goatBotRefusedText(refusedBy) : missing ? "This bot isn't available." : retryMember
            ? gt("Syncing your bots and recent activity.") : gt("Loading…")}
        </Text>
        {retryMember && !refusedBy && !missing ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Try again")}
            className="min-h-12 min-w-12 justify-center rounded-full bg-subtle-strong px-4 active:opacity-70"
            onPress={retryMember}
          >
            <Text className="font-goat-medium text-foreground">{gt("Try again")}</Text>
          </Pressable>
        ) : null}
      </View>
    );
  return (
    <BotDraftContext value={recovery}>
      <GoatBotScreen
        visible={focused}
        ownSheet={ownSheet}
        approvalCards={BotApprovalCards}
        questionCards={questionCards}
        foreground={foreground}
        seen={seen}
        member={member}
        main={main}
        directRoster={directRoster}
        rosterBots={listedBots}
        templateRetry={
          !directRoster?.refreshing && !taskId && member?.templateSetup !== undefined ? (
            <MobileBotTemplateRetry
              key={member.botId}
              bot={member}
              canRetry={manage.canCreate && manage.canUseTemplates}
              retry={manage.createTemplate}
            />
          ) : undefined
        }
        onRestoreMember={
          member !== null && member.state === "deleted" && manage.mayManage
            ? manage.connected
              ? () => manage.restore(member)
              : { unavailable: `Unavailable while ${member.name}'s computer is offline` }
            : undefined
        }
        taskId={taskId ? ChannelTaskId.make(taskId) : undefined}
        taskTitle={route.params?.taskTitle}
        attentionRequest={route.params?.attentionRequest}
        readSnapshot={chat !== null ? readSnapshot : null}
        onSendQueuedNow={(target) => sendQueued({ environmentId: target.environmentId, input: { threadId: ThreadId.make(target.threadId) } })}
        onStopBotTurn={(target) =>
          interrupt({
            environmentId: target.environmentId,
            input: { threadId: ThreadId.make(target.threadId), runId: RunId.make(target.runId) },
          })
        }
      />
    </BotDraftContext>
  );
}
