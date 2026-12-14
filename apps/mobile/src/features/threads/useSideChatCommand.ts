import { withoutPersistence } from "@goat2/client/persistence";
import { remoteSideChatForkCapability } from "@goat2/client/remote-capabilities";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import {
  AuthOrchestrationOperateScope,
  MessageId,
  ThreadId,
  type EnvironmentId,
} from "@goat2/contracts";
import type { EnvironmentShellState } from "@goat2/client-runtime/state/shell";
import * as Option from "effect/Option";
import { useRef } from "react";
import * as Dialog from "../../components/ui/Dialog";
import { uuidv4 } from "../../lib/uuid";
import { readEnvironmentScope } from "../../state/session";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreadShells, threadEnvironment } from "../../state/threads";
import { environmentShell } from "../../state/shell";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  clearComposerDraftContent,
  getComposerDraftSnapshot,
} from "../../state/use-composer-drafts";
import { findSideChat, parseSideChatCommand, remoteSideChatAllowed } from "./sideChatCommand";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import { useSafeGT } from "../../i18n/safeGT";
import { useOpenLinkedThread } from "./useOpenLinkedThread";

const pendingSideChats = new Map<
  string,
  {
    environmentId: EnvironmentId;
    parentId: string;
    targetId: ThreadId;
    generation: number;
    sequence: number;
    remote: boolean;
  }
>();
const startingSideChats = new Set<string>();
let stopWatching: (() => void) | undefined;
const environmentWatchers = new Map<EnvironmentId, () => void>();
const sideChatKey = (environmentId: string, parentId: string) =>
  JSON.stringify([environmentId, parentId]);

function isAuthoritativeThreadNotFoundError(error: unknown): boolean {
  if (error === null || typeof error !== "object") return false;
  const record = error as {
    readonly _tag?: unknown;
    readonly detail?: unknown;
    readonly cause?: unknown;
  };
  if (record._tag !== "OrchestrationV2DispatchCommandError") return false;
  if (record.detail !== "thread_not_found") return false;
  if (record.cause !== null && record.cause !== undefined && typeof record.cause === "object") {
    const cause = record.cause as { readonly code?: unknown; readonly reason?: unknown };
    if (cause.code !== undefined) {
      return cause.code === "not_found" && cause.reason === "thread_not_found";
    }
  }
  return true;
}

function stopIdleWatchers() {
  const activeEnvironments = new Set(
    [...pendingSideChats.values()]
      .filter((pending) => !pending.remote)
      .map((pending) => pending.environmentId),
  );
  for (const [environmentId, stop] of environmentWatchers) {
    if (!activeEnvironments.has(environmentId)) {
      stop();
      environmentWatchers.delete(environmentId);
    }
  }
  if (pendingSideChats.size === 0) {
    stopWatching?.();
    stopWatching = undefined;
  }
}

function reconcilePendingSideChats(threads: ReadonlyArray<EnvironmentThreadShell>) {
  for (const [key, pending] of pendingSideChats) {
    if (
      threads.some(
        (thread) =>
          thread.environmentId === pending.environmentId &&
          thread.id === pending.targetId &&
          thread.sideChatOf === pending.parentId,
      )
    ) {
      pendingSideChats.delete(key);
    }
  }
  stopIdleWatchers();
}

function reconcileEnvironment(environmentId: EnvironmentId, state: EnvironmentShellState) {
  for (const [key, pending] of pendingSideChats) {
    // Remote command sequences come from client-runtime's process-local counter, which is
    // incommensurable with shell snapshotSequence/removedAt; remote cards also arrive asynchronously
    // over Pen 2. Clear remote pending entries only via reconcilePendingSideChats or authoritative
    // thread_not_found, even when a local sibling keeps environmentWatchers subscribed.
    if (pending.environmentId !== environmentId || pending.remote) continue;
    const removedAt = state.removedAt.get(pending.targetId);
    const newSnapshot = state.generation > pending.generation;
    if (newSnapshot) pending.generation = state.generation;
    if (
      (removedAt !== undefined && removedAt >= pending.sequence) ||
      (newSnapshot &&
        Option.isSome(state.snapshot) &&
        state.snapshot.value.snapshotSequence >= pending.sequence)
    )
      pendingSideChats.delete(key);
  }
  stopIdleWatchers();
}

function rememberPendingSideChat(
  environmentId: EnvironmentId,
  parentId: string,
  targetId: ThreadId,
  sequence: number,
  remote: boolean,
) {
  const key = sideChatKey(environmentId, parentId);
  const stateAtom = environmentShell.stateValueAtom(environmentId);
  const state = appAtomRegistry.get(stateAtom);
  if (
    !remote &&
    state.generation > 0 &&
    Option.isSome(state.snapshot) &&
    state.snapshot.value.snapshotSequence >= sequence &&
    !state.snapshot.value.threads.some((thread) => thread.id === targetId)
  )
    return;
  const generation = state.generation;
  pendingSideChats.set(key, { environmentId, parentId, targetId, generation, sequence, remote });
  if (!remote && !environmentWatchers.has(environmentId)) {
    environmentWatchers.set(
      environmentId,
      appAtomRegistry.subscribe(stateAtom, (nextState) =>
        reconcileEnvironment(environmentId, nextState),
      ),
    );
  }
  stopWatching ??= appAtomRegistry.subscribe(
    environmentThreadShells.threadShellsAtom,
    reconcilePendingSideChats,
  );
  reconcilePendingSideChats(appAtomRegistry.get(environmentThreadShells.threadShellsAtom));
  if (!remote) {
    reconcileEnvironment(environmentId, appAtomRegistry.get(stateAtom));
  }
}

export function useSideChatCommand() {
  const gt = useSafeGT();
  const fork = useAtomCommand(threadEnvironment.forkAsSideChat, { reportFailure: false });
  const create = useAtomCommand(threadEnvironment.create, { reportFailure: false });
  const start = useAtomCommand(threadEnvironment.startTurn, { reportFailure: false });
  const open = useOpenLinkedThread();
  const busy = useRef(false);

  return async (input: {
    thread: EnvironmentThreadShell;
    threadKey: string;
    text: string;
    hasAttachmentsOrContext: boolean;
    connected: boolean;
    /** Runs once the side chat has started, before it opens; not on a refusal. */
    onStarted?: () => void;
  }): Promise<boolean> => {
    const command = parseSideChatCommand(input.text);
    if (command === null) return false;
    const { thread } = input;
    const remoteThread = isRemoteMachineThread(thread);
    if (
      !remoteSideChatAllowed({
        remote: remoteThread,
        threadId: thread.id,
        remoteSideChatSupported: remoteSideChatForkCapability(thread.environmentId),
      })
    ) {
      Dialog.alert(
        "Side chat unavailable",
        gt("Manage this thread on {machine}.", {
          machine: thread.source?.remoteMachine?.name ?? gt("the remote Mac"),
        }),
      );
      return true;
    }
    if (busy.current) return true;
    if (
      !input.connected ||
      !readEnvironmentScope(thread.environmentId, AuthOrchestrationOperateScope)
    ) {
      Dialog.alert(
        "Side chat unavailable",
        "Connect to this environment with permission to operate threads.",
      );
      return true;
    }
    if (thread.sideChatOf != null || thread.lineage.relationshipToParent === "subagent") {
      Dialog.alert(
        "Side chat unavailable",
        "Side chats cannot start from side chats or subagents.",
      );
      return true;
    }
    if (input.hasAttachmentsOrContext) {
      Dialog.alert(
        "Side chats take text only",
        "Remove the attachments and context, then send it again.",
      );
      return true;
    }
    busy.current = true;
    let startingKey: string | undefined;
    return (async () => {
      let targetId =
        findSideChat(
          appAtomRegistry.get(environmentThreadShells.threadShellsAtom),
          thread.environmentId,
          thread.id,
        )?.id ?? pendingSideChats.get(sideChatKey(thread.environmentId, thread.id))?.targetId;
      if (targetId === undefined) {
        const key = sideChatKey(thread.environmentId, thread.id);
        if (startingSideChats.has(key) || pendingSideChats.size + startingSideChats.size >= 128) {
          Dialog.alert(
            "Side chat unavailable",
            "Wait for the current side chat to finish starting.",
          );
          return true;
        }
        startingKey = key;
        startingSideChats.add(key);
        targetId = ThreadId.make(uuidv4());
        const title = `Side chat: ${thread.title}`;
        const forked =
          thread.latestRun === null || remoteThread
            ? null
            : await fork({
                environmentId: thread.environmentId,
                input: {
                  sourceThreadId: thread.id,
                  targetThreadId: targetId,
                  title,
                  creationSource: "mobile",
                },
              });
        if (forked?._tag === "Failure" && isAtomCommandInterrupted(forked)) return true;
        let sequence: number;
        if (forked === null || forked._tag === "Failure") {
          const created = await create({
            environmentId: thread.environmentId,
            input: {
              threadId: targetId,
              projectId: thread.projectId,
              title,
              modelSelection: withoutPersistence(thread.modelSelection),
              runtimeMode: thread.runtimeMode,
              interactionMode: "default",
              branch: thread.branch,
              worktreePath: thread.worktreePath,
              sideChatOf: thread.id,
              creationSource: "mobile",
            },
          });
          if (created._tag === "Failure") {
            if (!isAtomCommandInterrupted(created))
              Dialog.alert("Side chat not started", String(squashAtomCommandFailure(created)));
            return true;
          }
          sequence = created.value.sequence;
          targetId = created.value.threadId ?? targetId;
        } else sequence = forked.value.sequence;
        rememberPendingSideChat(thread.environmentId, thread.id, targetId, sequence, remoteThread);
      }
      if (command.prompt.length > 0) {
        const result = await start({
          environmentId: thread.environmentId,
          input: {
            threadId: targetId,
            message: {
              messageId: MessageId.make(uuidv4()),
              role: "user",
              text: command.prompt,
              attachments: [],
            },
            runtimeMode: thread.runtimeMode,
            interactionMode: "default",
            creationSource: "mobile",
          },
        });
        if (result._tag === "Failure") {
          if (!isAtomCommandInterrupted(result)) {
            const failure = squashAtomCommandFailure(result);
            const key = sideChatKey(thread.environmentId, thread.id);
            const clearedMissingPending =
              isAuthoritativeThreadNotFoundError(failure) &&
              pendingSideChats.get(key)?.targetId === targetId;
            if (clearedMissingPending) {
              pendingSideChats.delete(key);
              stopIdleWatchers();
            }
            Dialog.alert("Side chat not started", String(failure));
            if (clearedMissingPending) return true;
          }
          open({ environmentId: thread.environmentId, threadId: targetId });
          return true;
        }
      }
      input.onStarted?.();
      const current = getComposerDraftSnapshot(input.threadKey);
      if (
        current.text === input.text &&
        current.attachments.length === 0 &&
        (current.context?.records.length ?? 0) === 0
      )
        clearComposerDraftContent(input.threadKey);
      open({ environmentId: thread.environmentId, threadId: targetId });
      return true;
    })().finally(() => {
      if (startingKey !== undefined) startingSideChats.delete(startingKey);
      busy.current = false;
    });
  };
}
