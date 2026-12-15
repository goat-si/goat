import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { StackActions, useNavigation } from "@react-navigation/native";

import { parentThreadIsBelow } from "../../lib/android-workspace-navigation";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { useStableCallback } from "../../lib/useStableCallback";
import { canStartSideChat } from "../../state/answer-side-chat";
import { useQuietThreadShell } from "../../state/entities";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import { useThreadActionExecutor } from "../home/useThreadListActions";
import { remoteSideChatAllowed, scopedSideChatParentId } from "./sideChatCommand";
import { sideChatMarker, sideChatParentStatus } from "./sideChatMarker";
import { useRemoteSideChatSupported } from "./useRemoteSideChatSupported";
import { useSideChatCommand } from "./useSideChatCommand";

export interface SideChatHeaderAction {
  readonly id: string;
  readonly title: string;
  /** A quiet second line (iOS menu description, Android menu subtitle). */
  readonly subtitle?: string;
  readonly onPress: () => void;
}

/**
 * How a thread's header presents side chats, after GOAT 1 web's side chat surface
 * (apps/web/src/components/sideChat/SideChatSurface.tsx, 916b5ccc1b2): a side chat is titled
 * "Side chat" with its main thread and that thread's status, and offers the way back and the way
 * to end it; a main thread offers its side chat, which /side reopens while it lives.
 * The handlers are stable and read the latest thread, because the native header keeps menu
 * items until their titles change.
 */
export function useSideChatHeader(input: {
  readonly thread: EnvironmentThreadShell | null;
  readonly canOperateThread: boolean;
  readonly connected: boolean;
}): {
  readonly title: string | null;
  readonly subtitle: string | null;
  readonly actions: ReadonlyArray<SideChatHeaderAction>;
} {
  const navigation = useNavigation();
  const sideChatCommand = useSideChatCommand();
  const executeAction = useThreadActionExecutor();
  const { thread } = input;
  const remoteSideChatSupported = useRemoteSideChatSupported(thread?.environmentId ?? null);
  const sideChatParentId = thread === null ? null : scopedSideChatParentId(thread);
  const parentShell = useQuietThreadShell(
    thread === null || sideChatParentId === null
      ? null
      : { environmentId: thread.environmentId, threadId: sideChatParentId },
  );
  const marker = thread === null ? null : sideChatMarker(thread, parentShell);
  const parent = marker?.parent ?? null;

  const backToMainThread = useStableCallback(() => {
    if (parent === null) {
      navigation.goBack();
      return;
    }
    const target = { environmentId: parent.environmentId, threadId: parent.threadId };
    const state = navigation.getState();
    // Pop when the side chat was opened from its main thread, so screens never pile up.
    navigation.dispatch(
      state && parentThreadIsBelow(state, target)
        ? StackActions.pop()
        : StackActions.replace("Thread", target),
    );
  });
  const archiveSideChat = useStableCallback(() => {
    if (thread === null) return;
    void executeAction("archive", thread).then((archived) => {
      if (archived) backToMainThread();
    });
  });
  const openSideChat = useStableCallback(() => {
    if (thread === null) return;
    void sideChatCommand({
      thread,
      threadKey: scopedThreadKey(thread.environmentId, thread.id),
      text: "/side",
      hasAttachmentsOrContext: false,
      connected: input.connected,
    });
  });

  if (thread === null) return { title: null, subtitle: null, actions: [] };
  const remote = isRemoteMachineThread(thread);
  const canArchiveSideChat = input.canOperateThread && !remote;
  const canOpenSideChat =
    input.canOperateThread &&
    remoteSideChatAllowed({
      remote,
      threadId: thread.id,
      remoteSideChatSupported,
    });

  if (marker !== null) {
    const status = parent !== null && parentShell !== null ? sideChatParentStatus(parentShell) : null;
    return {
      title: "Side chat",
      subtitle: parent !== null && status !== null ? `${parent.title} · ${status.label}` : null,
      // Going back only navigates, so it needs no permission; archiving changes the thread.
      actions: [
        ...(parent !== null
          ? [{ id: "side-chat-back", title: "Back to main thread", onPress: backToMainThread }]
          : []),
        ...(canArchiveSideChat
          ? [{ id: "side-chat-archive", title: "Archive side chat", onPress: archiveSideChat }]
          : []),
      ],
    };
  }

  return {
    title: null,
    subtitle: null,
    actions:
      canOpenSideChat && canStartSideChat(thread)
        ? [{ id: "side-chat-open", title: "Open side chat", onPress: openSideChat }]
        : [],
  };
}
