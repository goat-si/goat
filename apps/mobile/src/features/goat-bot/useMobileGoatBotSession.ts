import {
  filterMobileBotTurnItems,
  isSuppressedMobileAssistantMessage,
} from "../../lib/mobileInternalTurnNotice";
import { expectedOwner, localBotCommandsAllowed, logicalBot, routeStillLive, sameOwner, type MobilePoolRoute, type ExpectedPoolOwner } from "./mobilePoolOwner";
import { mobileBotOpenChats } from "./mobileBotChatTabs";
import { useSafeGT } from "../../i18n/safeGT";
import { useMobileBotProposalDecision } from "./useMobileBotProposalDecision";
import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { deriveThreadActivityRun } from "@goat2/client-runtime/state/thread-execution";
import {
  buildGoatBotTimeline,
  createGoatBotSendQueue,
  goatBotItemReaders,
  goatBotHomeReadBack,
  goatBotRefusedBy,
  resolveGoatBotAvailability,
  canSendToGoatBot,
  goatBotActivity,
  goatBotActivityTask,
  goatBotTurnsWaiting,
  goatBotReplyingSince,
  goatBotEnsureFailure,
  GoatBotUnreachable,
  GOAT_BOT_NOT_ACCEPTED,
  initialGoatBotEnsure,
  observeResidentAtom,
  residentAtomValue,
  retryGoatBotEnsure,
  settleGoatBotEnsure,
  startGoatBotEnsure,
  syncGoatBotEnsure,
  memberBotRef,
  botManageFailure,
  type GoatBotEnsureMachine,
  type GoatBotAvailability,
  type GoatBotPendingInput,
  type GoatBotRouteTo,
} from "@goat2/client-runtime/goatBot";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import { couldBeBotNoReplyPlaceholderPrefix } from "@goat2/client/bot-notify-dedup";
import { hasGoat2ConfirmedClientRequestId } from "@goat2/client/thread-confirmation";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { AuthOrchestrationReadScope, sessionGrantsScope, type AuthSessionState } from "@goat2/contracts";
import {
  isAtomCommandInterrupted,
  runAtomCommand,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import type {
  BotId,
  BotProfile,
  ChannelBotRef,
  ChannelQuestionId,
  ChannelTaskId,
  EnvironmentId,
  ScopedThreadRef,
  ThreadId,
} from "@goat2/contracts";
import { AsyncResult, Atom } from "effect/reactivity";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useSyncExternalStore,
} from "react";

import { environmentCatalog } from "../../connection/catalog";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import {
  composerAttachmentFileReferenceKey,
  retainComposerAttachmentFile,
  retainComposerAttachmentUpload,
} from "../../lib/composerAttachmentFiles";
import { uuidv4 } from "../../lib/uuid";
import { appAtomRegistry } from "../../state/atom-registry";
import { channelEnvironment, readPoolBot } from "../../state/channels";
import { useEnvironmentQuery } from "../../state/query";
import { updateMobilePreferencesAtom } from "../../state/preferences";
import { environmentSession } from "../../state/session";
import { environmentThreadDetails } from "../../state/threads";
import { useGoatBotTimelineVisibleTurnItems } from "../../state/use-thread-detail";
import { useServerConfigs, useThreadShell } from "../../state/entities";
import { useEnvironmentShellReadiness } from "../../state/shell";
import { useReplying } from "./useReplying";
import { deriveSessionLiveStatus, mobileBotActiveWork } from "./mobileBotLiveStatus";
import { goatBotWorkRevision } from "./goatBotWorkRevision";
import { markMobileGoatBotMember, mobileGoatBotMemberActive } from "./mobileGoatBotMembers";
import type { MobileBotChatTabAction } from "./mobileBotChatTabs";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";
import { pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { useMobileTaskChips } from "./useMobileTaskChips";
import { goatBotOutboxStore } from "./goatBotOutboxStore";
import { goatBotSettingsOwnerId } from "./goatBotSettingsSession";
import { useGoatBotOwnSheetCover } from "./useGoatBotOwnSheetCover";
import {
  settleMobileGoatBotEnsure,
  goatBotSessionKey,
  mobileGoatBotWaitingForHome,
  type MobileGoatBotNotHome,
  type MobileGoatBotEnsureDestination,
} from "./mobileGoatBotEnsure";
import {
  type GoatBotKeptWork,
  useWorkScope,
  useKeptWhileOffline,
  useWorkRefused,
} from "./useKeptWhileOffline";

const NO_ITEMS: ReturnType<typeof useGoatBotTimelineVisibleTurnItems> = [];
const NO_TASK_IDS: ReadonlyArray<string> = [];
// A chat with no conversation to read has no history on its way.
const NO_HISTORY_STATUS = Atom.make<string>("live").pipe(
  Atom.withLabel("goat-bot-history-status:none"),
);

interface Session {
  readonly route: MobilePoolRoute | undefined;
  readonly machine: GoatBotEnsureMachine;
  readonly notHome: MobileGoatBotNotHome | null;
  readonly bot: ChannelBotRef | null;
  /** A display anchor while the preference write lags. Never used to dispatch. */
  readonly history: {
    readonly bot: ChannelBotRef;
    readonly savedThreadId: string | null;
    readonly homeKey: string;
  } | null;
  readonly connected: boolean;
  readonly canOperate: boolean;
  readonly queue: ReturnType<typeof createGoatBotSendQueue<DraftComposerAttachment>>;
  readonly pending: ReadonlyArray<GoatBotPendingInput>;
  readonly retain: (key: string, attachments: ReadonlyArray<DraftComposerAttachment>) => void;
  readonly dispose: () => void;
}

/** The confirmed main bot when a message may go to this thread: main's own or an active member's. */
function sendTarget(
  current: Session | undefined,
  bot: { readonly environmentId: EnvironmentId; readonly threadId: string },
) {
  const main = current?.bot;
  if (!main || main.environmentId !== bot.environmentId || !routeStillLive(current.route, bot.environmentId)) return null;
  return main.threadId === bot.threadId ||
    mobileGoatBotMemberActive(bot.environmentId, bot.threadId)
    ? main
    : null;
}

const sessions = new Map<EnvironmentId, Session>();
const listeners = new Set<() => void>();
const EMPTY_PENDING: ReadonlyArray<GoatBotPendingInput> = [];
const NO_KEYS: ReadonlySet<string> = new Set();
/** Upper bound on confirmed keys matched per displayed snapshot so cache checks stay bounded. */
const MAX_GOAT2_SHOWN_KEYS_PER_SNAPSHOT = 128;

/**
 * The pending sends for the displayed thread whose rows the shown conversation snapshot already
 * holds, by the key each send used as its idempotency key. Strictly scoped to the displayed
 * `(environmentId, threadId)`, bound to the resident projection when present, and gated on the
 * current snapshot actually holding `user_message` rows so stale/cross-thread ids never leak.
 */
function goat2HostShownKeys(
  environmentId: string | null,
  threadId: string | null,
  pending: ReadonlyArray<GoatBotPendingInput>,
  items: ReadonlyArray<{ readonly item: { readonly type: string } }>,
  projection: { readonly messages?: object } | null,
): ReadonlySet<string> {
  if (environmentId === null || threadId === null || pending.length === 0 || items.length === 0) {
    return NO_KEYS;
  }
  let userMessageCount = 0;
  for (const entry of items) {
    if (entry.item.type === "user_message") userMessageCount += 1;
  }
  if (userMessageCount === 0) return NO_KEYS;
  const maxMatches = Math.min(userMessageCount, MAX_GOAT2_SHOWN_KEYS_PER_SNAPSHOT);
  const shown = new Set<string>();
  for (const entry of pending) {
    if (shown.size >= maxMatches) break;
    // Never confirm or acknowledge another bot thread's pending sends from this thread's snapshot.
    if (entry.threadId !== undefined && entry.threadId !== threadId) continue;
    const clientRequestId = entry.clientKey;
    if (
      hasGoat2ConfirmedClientRequestId({
        environmentId,
        threadId,
        ...(projection === null ? {} : { projection }),
        clientRequestId,
      })
    ) {
      shown.add(clientRequestId);
    }
  }
  return shown.size === 0 ? NO_KEYS : shown;
}
const NO_PERMISSION = Atom.make(false);
const NO_CONNECTION = Atom.make(null);
const NO_SESSION_STATE = Atom.make<AsyncResult.AsyncResult<AuthSessionState, unknown> | null>(null);
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
function update(environmentId: EnvironmentId, session: Session) {
  const couldSend = sessionCanSend(sessions.get(environmentId));
  sessions.set(environmentId, session);
  // Messages held while the computer could not take them go by themselves once it can (H-36).
  if (!couldSend && sessionCanSend(session)) session.queue.resume();
  for (const listener of listeners) listener();
}

function sessionCanSend(session: Session | undefined): boolean {
  return (
    session !== undefined &&
    session.connected &&
    session.canOperate &&
    session.bot !== null &&
    session.machine.ensure.state === "confirmed"
  );
}

export async function disposeMobileGoatBotEnvironment(environmentId: EnvironmentId): Promise<void> {
  const session = sessions.get(environmentId);
  if (session) {
    session.dispose();
    sessions.delete(environmentId);
    for (const listener of listeners) listener();
  }
  // A removed or revoked computer keeps no unsent messages on this phone, with or without a session.
  await goatBotOutboxStore.clear(environmentId);
}

/** A member's conversation, before the main bot is confirmed on this connection too. */
function memberBotTarget(member: BotProfile, main: ChannelBotRef | null) {
  return main === null
    ? { environmentId: member.environmentId, threadId: member.sessionThreadId }
    : memberBotRef(member, main);
}

function newSession(environmentId: EnvironmentId): Session {
  // A message's uploads, by its key, so a retry names the same files as the first attempt.
  const uploads = new Map<string, ReadonlyArray<DraftComposerAttachment>>();
  const retained = new Map<
    string,
    ReadonlyArray<{ readonly fileKey: string | null; readonly release: () => void }>
  >();
  const retainedUploadKeys = new Map<string, Set<string>>();
  let cleanupModule: Promise<typeof import("../../state/use-composer-drafts")> | undefined;
  const activeUploads = new Map<
    string,
    {
      readonly controller: AbortController;
      transfer: Promise<void> | null;
      fileKey: string | null;
    }
  >();
  let disposed = false;
  // Queue.restore reconstructs bot refs. Keep the original fence by request id across
  // every save, wait, retry and process restart instead of deriving one at delivery.
  const fences = new Map<string, ExpectedPoolOwner | undefined>();
  const retainUploads = (key: string, attachments: ReadonlyArray<DraftComposerAttachment>) => {
    const releases = [...(retained.get(key) ?? [])];
    const ids = retainedUploadKeys.get(key) ?? new Set<string>();
    for (const attachment of attachments) {
      if (
        attachment.uploadEnvironmentId === undefined ||
        attachment.uploadedAttachmentId === undefined
      )
        continue;
      const id = JSON.stringify([attachment.uploadEnvironmentId, attachment.uploadedAttachmentId]);
      if (ids.has(id)) continue;
      ids.add(id);
      releases.push({
        fileKey: null,
        release: retainComposerAttachmentUpload(
          attachment.uploadEnvironmentId,
          attachment.uploadedAttachmentId,
        ),
      });
    }
    retained.set(key, releases);
    retainedUploadKeys.set(key, ids);
  };
  const cleanup = (files: ReadonlyArray<DraftComposerAttachment>) => {
    cleanupModule ??= import("../../state/use-composer-drafts").catch((error: unknown) => {
      cleanupModule = undefined;
      throw error;
    });
    void cleanupModule
      .then(({ releaseUnusedComposerAttachmentFiles }) =>
        releaseUnusedComposerAttachmentFiles(
          disposed
            ? files.map(({ uploadedAttachmentId: _id, uploadEnvironmentId: _env, ...file }) => file)
            : files,
        ),
      )
      .catch((error) => console.warn("[goat-bot] could not release attachment files", error));
  };
  const forget = (key: string, attachments: ReadonlyArray<DraftComposerAttachment>) => {
    const files = uploads.get(key) ?? attachments;
    uploads.delete(key);
    const upload = disposed ? activeUploads.get(key) : undefined;
    const heldKey = upload?.transfer ? upload.fileKey : null;
    const held = (retained.get(key) ?? []).filter(
      (item) => heldKey !== null && item.fileKey === heldKey,
    );
    for (const item of retained.get(key) ?? []) if (!held.includes(item)) item.release();
    retained.delete(key);
    retainedUploadKeys.delete(key);
    const heldFiles =
      heldKey === null
        ? []
        : files.filter(
            (file) =>
              file.fileUri !== undefined &&
              composerAttachmentFileReferenceKey(file.fileUri) === heldKey,
          );
    const otherFiles =
      heldKey === null
        ? files
        : files.filter(
            (file) =>
              file.fileUri === undefined ||
              composerAttachmentFileReferenceKey(file.fileUri) !== heldKey,
          );
    if (otherFiles.length > 0 || files.length === 0) cleanup(otherFiles);
    if (upload?.transfer && held.length > 0) {
      // A transfer that ignores abort keeps only its own file while it is still in use.
      void upload.transfer
        .then(
          () => undefined,
          () => undefined,
        )
        .then(() => {
          for (const item of held) item.release();
          cleanup(heldFiles);
        })
        .catch((error) => console.warn("[goat-bot] could not release attachment files", error));
    }
  };
  // Saves wait for the kept messages to be read back and then write the newest list (merged with them),
  // so a list taken before the read never overwrites them. A save after a failed read reads again first
  // and writes nothing until a read succeeds; a removed computer's session saves nothing more.
  let restoring: Promise<void> = Promise.resolve();
  let readKept: () => Promise<void> = () => Promise.resolve();
  let newestRecords: Parameters<typeof goatBotOutboxStore.save>[1] = [];
  const queue = createGoatBotSendQueue<DraftComposerAttachment>({
    onSubmit: (key) => {
      if (fences.has(key)) return;
      const owner = sessions.get(environmentId)?.route?.owner;
      fences.set(key, owner && expectedOwner(owner));
    },
    onForget: (key, attachments) => {
      fences.delete(key);
      forget(key, attachments);
    },
    makeKey: uuidv4,
    persist: (records) => {
      newestRecords = records.map((record) => {
        const expectedPoolOwner = fences.get(record.clientKey);
        return expectedPoolOwner ? { ...record, expectedPoolOwner } : record;
      });
      restoring = restoring.catch(() => readKept());
      return restoring.then(() =>
        disposed ? undefined : goatBotOutboxStore.save(environmentId, newestRecords),
      );
    },
    onChange: () => {
      const current = sessions.get(environmentId);
      if (current) update(environmentId, { ...current, pending: current.queue.pendingInputs() });
    },
    canDispatch: (bot) => {
      const current = sessions.get(environmentId);
      return (
        !disposed &&
        current?.connected === true &&
        current.canOperate &&
        current.machine.ensure.state === "confirmed" &&
        sendTarget(current, bot) !== null
      );
    },
    send: async ({ clientKey, text, attachments, receivedAt, bot, taskId, questionId, routeTo }) => {
      const expectedPoolOwner = fences.get(clientKey);
      const checkTarget = () => {
        const current = sessions.get(environmentId);
        const main = sendTarget(current, bot);
        if (!sameOwner(expectedPoolOwner, current?.route?.owner)) {
          throw Object.assign(new Error("GOAT Bot isn't available"), {
            deliverableProblem: "The bot’s computer changed. Write a new message to send there.",
          });
        }
        if (!main || !sessionCanSend(current)) throw new Error("GOAT Bot isn't available");
        return main;
      };
      const main = checkTarget();
      // Each message goes to the bot it was written to, in the main bot's project.
      const fullBot = { ...main, threadId: bot.threadId };
      // Upload code loads only for messages that carry files.
      let files;
      if (attachments.length === 0) {
        files = [];
      } else {
        const controller = new AbortController();
        const upload = {
          controller,
          transfer: null as Promise<void> | null,
          fileKey: null as string | null,
        };
        activeUploads.set(clientKey, upload);
        const settled = import("./goatBotAttachments").then(({ uploadGoatBotAttachments }) =>
          uploadGoatBotAttachments({
            environmentId,
            signal: controller.signal,
            onLocalTransfer: (transfer, attachment) => {
              upload.transfer = transfer;
              upload.fileKey =
                attachment.fileUri === undefined
                  ? null
                  : composerAttachmentFileReferenceKey(attachment.fileUri);
              const clear = () => {
                if (upload.transfer === transfer) {
                  upload.transfer = null;
                  upload.fileKey = null;
                }
              };
              void transfer.then(clear, clear);
            },
            attachments: uploads.get(clientKey) ?? attachments,
            remember: (uploaded) => {
              if (disposed) {
                cleanup(uploaded);
                return;
              }
              uploads.set(clientKey, uploaded);
              retainUploads(clientKey, uploaded);
            },
          }),
        );
        try {
          files = await settled;
        } finally {
          activeUploads.delete(clientKey);
        }
      }
      if (disposed) throw new Error("GOAT Bot environment was removed");
      checkTarget();
      const input = goatBotIngestInput({
        bot: fullBot,
        text,
        attachments: files,
        clientMessageId: clientKey,
        receivedAt,
        ...(taskId === undefined ? {} : { taskId }),
        ...(questionId === undefined ? {} : { questionId }),
        // Addressed to another bot: the host delivers it to that bot's chat or refuses it (bot_target.rs).
        ...(routeTo === undefined ? {} : { targetBotId: routeTo.botId as BotId }),
      });
      const result = await runAtomCommand(appAtomRegistry, channelEnvironment.ingest, {
        environmentId,
        input: expectedPoolOwner ? { ...input, expectedPoolOwner } : input,
      });
      if (result._tag === "Failure") {
        const failure = squashAtomCommandFailure(result);
        // A bot that cannot take the message: the row says so in the host's words and is never resent.
        const problem =
          routeTo !== undefined && typeof failure === "object" && failure !== null && "deliverableProblem" in failure
            ? failure.deliverableProblem
            : undefined;
        if (typeof problem === "string" && problem.length > 0) return { requestKey: clientKey, rejected: problem };
        throw failure;
      }
      if (attachments.length > 0) {
        forget(clientKey, attachments);
      }
      return {
        requestKey: result.value.inputId,
        ...(result.value.state === "rejected"
          ? {
              rejected: GOAT_BOT_NOT_ACCEPTED,
            }
          : {}),
      };
    },
  });
  const session: Session = {
    route: undefined,
    machine: initialGoatBotEnsure,
    notHome: null,
    bot: null,
    history: null,
    connected: false,
    canOperate: false,
    queue,
    pending: EMPTY_PENDING,
    retain: (key, attachments) => {
      retained.set(
        key,
        attachments.flatMap((attachment) =>
          attachment.fileUri === undefined
            ? []
            : [
                {
                  fileKey: composerAttachmentFileReferenceKey(attachment.fileUri),
                  release: retainComposerAttachmentFile(attachment.fileUri, () => {}),
                },
              ],
        ),
      );
      retainUploads(key, attachments);
    },
    dispose: () => {
      disposed = true;
      for (const upload of activeUploads.values()) upload.controller.abort();
      queue.dispose();
    },
  };
  readKept = () => {
    const read = goatBotOutboxStore.load(environmentId).then((records) => {
      if (disposed || records.length === 0) return;
      const before = new Set(queue.pendingInputs().map((input) => input.clientKey));
      for (const record of records) {
        if (!before.has(record.clientKey)) fences.set(record.clientKey, record.expectedPoolOwner);
      }
      queue.restore(records);
      const held = new Set(queue.pendingInputs().map((input) => input.clientKey));
      for (const record of records) {
        if (!before.has(record.clientKey) && held.has(record.clientKey) && record.attachments.length > 0)
          session.retain(record.clientKey, record.attachments);
      }
      if (sessionCanSend(sessions.get(environmentId))) queue.resume();
    });
    read.catch((error: unknown) =>
      console.warn("[goat-bot] could not read kept messages; nothing is saved over them", error),
    );
    return read;
  };
  restoring = readKept();
  return session;
}

/** A stable snapshot and a single ensure/send queue per destination environment. */
/** A worker thread's detail only while another screen keeps it loaded; never loads it. */
function useResidentThreadProjection(ref: ScopedThreadRef | null) {
  const atom = ref === null ? null : environmentThreadDetails.threadAtom(ref);
  const resident = atom !== null && residentAtomValue(appAtomRegistry, atom) !== null;
  const subscribe = useCallback(
    (onChange: () => void) =>
      atom === null || !resident ? () => {} : observeResidentAtom(appAtomRegistry, atom, onChange),
    [atom, resident],
  );
  const thread = useSyncExternalStore(subscribe, () =>
    atom === null ? null : residentAtomValue(appAtomRegistry, atom),
  );
  return thread?.projection ?? null;
}

export interface DirectRosterAccess {
  readonly refreshing: boolean;
  readonly isCurrent: () => boolean;
}

/**
 * GOAT Bot's conversation on this phone. With a member, the same environment session sends to
 * that member's own conversation once the environment's bot is confirmed.
 */
export function useMobileGoatBotSession(
  visible: boolean,
  requestedTaskId?: ChannelTaskId | null,
  member: BotProfile | null = null,
  /** One of the bot's chat tabs (#4246) the screen shows instead of its session thread; null = the session thread. */
  chatThreadId: ThreadId | null = null,
  main: BotProfile | null = null,
  directRoster?: DirectRosterAccess,
  /**
   * The chat's route and the owner of the settings sheet straight above it (null when none). While
   * that owner is this chat's own and the conversation stays live, the conversation stays drawn (its
   * history, rows, activity and live status). Ensuring, sending, typing, acknowledgements and
   * refreshes still follow visible.
   */
  ownSheet: { readonly routeKey: string; readonly coveringOwner: string | null } | null = null,
) {
  const home = useMobileGoatBotHomeMode();
  const route = home.poolRoute;
  const environment = route === undefined
    ? pickMobileGoatBotHomeEnvironment(home.environments, home.botRef, home.pickedEnvironmentId)
    : route && home.environments.find((entry) => entry.environmentId === route.environmentId);
  const relayed = !!route && route.owner.nodeId !== route.environmentId;
  const profile = member ?? main;
  const logical = route && profile && logicalBot(route.owner, profile.botId);
  const mapped = route === undefined || !!(route && logical && main && profile &&
    main.role === "main" && main.state === "active" && main.environmentId === route.environmentId &&
    (!route.mainId || route.mainId === main.botId) && logicalBot(route.owner, main.botId) &&
    profile.environmentId === route.environmentId && profile.state === "active" &&
    (!chatThreadId || mobileBotOpenChats(profile).includes(chatThreadId)));
  const savedBot = route === undefined ? home.botRef : null;
  const environmentId = environment?.environmentId ?? null;
  // The computer the bot belongs to even while this device does not list it.
  const savedEnvironmentId = home.botRef?.environmentId ?? home.pickedEnvironmentId ?? null;
  // A refusal clears the Pool route before the transport necessarily closes.
  // Keep its denial visible without resolving a local conversation or writer.
  const refusalSource = route === null
    ? home.environments.find((entry) => entry.environmentId === savedEnvironmentId)
    : environment;
  const refused = refusalSource?.refused === true;
  const configs = useServerConfigs();
  const capabilities =
    environmentId === null ? undefined : configs.get(environmentId)?.environment.capabilities;
  const supportsTaskThreads = capabilities?.goatBotTaskThreads === true;
  // A host that takes no input tied to a task (GOAT 2: no ledger tasks) refuses it. Home opens such
  // a task's thread instead of its screen; a task screen reached anyway sends nothing, so a follow-up
  // never reaches the bot without the work it meant.
  const canIngestTask = useAtomValue(
    environmentId === null || !supportsTaskThreads || requestedTaskId == null
      ? NO_PERMISSION
      : channelEnvironment.ingest.permissionAtom(environmentId, { taskId: requestedTaskId }),
  );
  const taskId = supportsTaskThreads ? requestedTaskId : null;
  const taskInputRefused = taskId != null && !canIngestTask;
  const threads = useEnvironmentQuery(
    environmentId !== null && environment?.connected && !refused && supportsTaskThreads
      ? channelEnvironment.listBotThreads({
          environmentId,
          input: member === null ? {} : { botId: member.botId },
        })
      : null,
  );
  // Offline the list is not read; the last answer for this computer and bot still decides which
  // task cards the chat leaves to Home, and Home gets that same answer to list them from.
  const workScope = useWorkScope(environmentId, member?.botId ?? null);
  const refusedWork = useWorkRefused(workScope, threads, environment?.refused === true);
  const keptList = useKeptWhileOffline(
    refusedWork ? null : threads.data,
    workScope,
    !refusedWork && (environment?.connected !== true || capabilities === undefined),
    !refusedWork && threads.isPending,
  );
  const keptWork: GoatBotKeptWork | null =
    keptList === null ? null : { scope: workScope, list: keptList };
  const keptTaskIds = useMemo(
    () =>
      keptList === null
        ? null
        : keptList.rows.flatMap((row) => (row.kind === "task" ? [row.task.taskId] : [])),
    [keptList],
  );
  const knownTaskIds = keptTaskIds ?? NO_TASK_IDS;
  const connection = useAtomValue(
    environmentId === null ? NO_CONNECTION : environmentCatalog.stateAtom(environmentId),
  );
  const generation =
    connection !== null && AsyncResult.isSuccess(connection) ? connection.value.generation : null;
  const canEnsure = useAtomValue(
    environmentId === null
      ? NO_PERMISSION
      : channelEnvironment.ensureBot.permissionAtom(environmentId),
  );
  const canIngest = useAtomValue(
    environmentId === null
      ? NO_PERMISSION
      : channelEnvironment.ingest.permissionAtom(environmentId),
  );
  const sessionStateResult = useAtomValue(
    environmentId === null || typeof environmentSession?.sessionStateAtom !== "function"
      ? NO_SESSION_STATE
      : environmentSession.sessionStateAtom(environmentId),
  );
  const sessionPending =
    sessionStateResult !== undefined &&
    sessionStateResult !== null &&
    AsyncResult.isInitial(sessionStateResult);
  const savePreferences = useAtomSet(updateMobilePreferencesAtom);
  const getSnapshot = () => (environmentId === null ? undefined : sessions.get(environmentId));
  const session = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  const connected = environment?.connected === true && !refused;
  const capable = environment?.supportsChannelLedger === true;
  const selection = home.home;
  const homeKey = route ? JSON.stringify([route.sourceId, expectedOwner(route.owner), home.account, main?.sessionThreadId])
    : !selection.supported
    ? "legacy"
    : selection.resolution.state === "claimed"
      ? `${selection.resolution.claim.environmentId}:${selection.resolution.claim.claimedAt}:${selection.resolution.claim.claimId}`
      : selection.resolution.state;
  const settingsSnapshot = environment?.settingsSnapshot ?? null;
  const homeReady = home.loaded && mapped && (!!route || !selection.supported || goatBotHomeReadBack(selection));
  const connectionKey =
    connected && capable && mapped ? goatBotSessionKey({ environmentId, generation, homeKey }) : null;
  // Keep the confirmed history and draft address while a direct roster read
  // revalidates the member. It cannot authorize a send, including a late tap.
  const refreshingRoster = directRoster?.refreshing === true;
  const isRosterCurrent = directRoster?.isCurrent;
  const canOperate =
    !refreshingRoster &&
    !refused &&
    canEnsure &&
    canIngest &&
    homeReady &&
    !mobileGoatBotWaitingForHome(session?.notHome ?? null, homeKey, settingsSnapshot);
  const selectedDestination = useRef<
    (MobileGoatBotEnsureDestination & { readonly homeKey: string }) | null
  >(null);
  useLayoutEffect(() => {
    selectedDestination.current = { environmentId, connectionKey, homeKey };
    return () => {
      selectedDestination.current = null;
      if (environmentId === null) return;
      const previous = sessions.get(environmentId);
      // Returning to this environment must start a fresh request, even if the
      // old connection generation has not changed.
      if (previous && previous.machine.pending !== null) {
        update(environmentId, {
          ...previous,
          machine: retryGoatBotEnsure(previous.machine),
        });
      }
    };
  }, [environmentId, connectionKey, homeKey]);

  useEffect(() => {
    if (environmentId === null) return;
    const previous = sessions.get(environmentId) ?? session ?? newSession(environmentId);
    const waiting = mobileGoatBotWaitingForHome(previous.notHome, homeKey, settingsSnapshot);
    const notHome = waiting ? previous.notHome : null;
    const machine = syncGoatBotEnsure(
      previous.notHome !== null && !waiting
        ? retryGoatBotEnsure(previous.machine)
        : previous.machine,
      connectionKey,
    );
    let current = previous;
    if (
      !sessions.has(environmentId) ||
      machine !== previous.machine ||
      notHome !== previous.notHome ||
      (refused && previous.history !== null) ||
      previous.connected !== connected ||
      previous.canOperate !== canOperate
    ) {
      current = {
        ...previous,
        route: route ?? undefined,
        machine,
        notHome,
        connected,
        canOperate,
        history: refused ? null : previous.history,
        bot: machine === previous.machine && !refused ? previous.bot : null,
      };
      update(environmentId, current);
    }
    if (
      !visible ||
      !home.loaded ||
      !homeReady ||
      waiting ||
      connectionKey === null ||
      refreshingRoster ||
      !canEnsure ||
      current.machine.ensure.state !== "idle"
    )
      return;
    const request = startGoatBotEnsure(current.machine);
    update(environmentId, { ...current, machine: request.machine });
    const settle = (
      result: Parameters<typeof settleGoatBotEnsure>[2],
      bot: ChannelBotRef | null = null,
      notHome = false,
    ) => {
      const latest = sessions.get(environmentId);
      if (!latest || latest.queue !== current.queue) return;
      const liveConnection = appAtomRegistry.get(environmentCatalog.stateAtom(environmentId));
      const selected = selectedDestination.current;
      const liveConnectionKey =
        AsyncResult.isSuccess(liveConnection) &&
        liveConnection.value.phase === "connected" &&
        selected
          ? goatBotSessionKey({
              environmentId,
              generation: liveConnection.value.generation,
              homeKey: selected.homeKey,
            })
          : null;
      const settled = settleMobileGoatBotEnsure(
        latest.machine,
        request.token,
        result,
        { environmentId, connectionKey },
        selected && {
          environmentId: selected.environmentId,
          connectionKey: selected.connectionKey === liveConnectionKey ? liveConnectionKey : null,
        },
      );
      if (settled === latest.machine) return;
      update(environmentId, {
        ...latest,
        machine: notHome ? retryGoatBotEnsure(latest.machine) : settled,
        notHome: notHome ? { homeKey, settingsSnapshot } : null,
        bot,
        history: bot ? { bot, savedThreadId: home.botRef?.threadId ?? null, homeKey } : null,
        canOperate: notHome ? false : latest.canOperate,
      });
      if (bot && !route) savePreferences({ goatBotRef: bot });
    };
    const settleFailure = (error: unknown) => {
      const reason =
        typeof error === "object" && error !== null && "reason" in error ? error.reason : null;
      const legacy = reason === "legacy_active";
      settle(
        legacy
          ? { kind: "legacy_active" }
          : {
              kind: "failed",
              ...goatBotEnsureFailure(error),
            },
        null,
        reason === "not_home",
      );
    };
    void (async () => {
      const result = route && main
        ? await runAtomCommand(appAtomRegistry, readPoolBot, {
            environmentId,
            input: { botId: main.botId, expectedPoolOwner: expectedOwner(route.owner) },
          })
        : await runAtomCommand(appAtomRegistry, channelEnvironment.ensureBot, {
            environmentId,
            input: {},
          });
      if (result._tag === "Failure") {
        if (isAtomCommandInterrupted(result)) {
          settleFailure(new GoatBotUnreachable());
          return;
        }
        settleFailure(squashAtomCommandFailure(result));
        return;
      }
      const bot = "bot" in result.value ? result.value.bot : result.value;
      if (!bot || (route && (bot.environmentId !== environmentId ||
        bot.threadId !== main?.sessionThreadId || !routeStillLive(route, environmentId)))) {
        settle({ kind: "failed", message: "Waiting for the bot’s computer." });
        return;
      }
      settle({ kind: "confirmed", bot }, bot);
    })().catch(settleFailure);
  }, [
    environmentId,
    connected,
    refused,
    connectionKey,
    canOperate,
    canEnsure,
    refreshingRoster,
    home.loaded,
    route,
    main?.botId,
    main?.sessionThreadId,
    home.botRef?.threadId,
    homeReady,
    homeKey,
    settingsSnapshot,
    visible,
    savePreferences,
    session,
  ]);

  const ensure =
    session?.machine.generation === connectionKey
      ? session.machine.ensure
      : initialGoatBotEnsure.ensure;
  const confirmedBot = ensure.state === "confirmed" ? (session?.bot ?? null) : null;
  // The saved preference can still point at a previous conversation. Do not change
  // the feed key during revalidation of the same destination, even for one render.
  const history = session?.history;
  const waitingForConfirmation =
    (ensure.state === "idle" || ensure.state === "pending") &&
    (environment?.connecting || (connected && (sessionPending || canEnsure))) &&
    !environment?.refused &&
    history != null &&
    history.homeKey === homeKey &&
    history.bot.environmentId === environmentId &&
    (route
      ? mapped && history.bot.threadId === main?.sessionThreadId && routeStillLive(route, route.environmentId)
      : savedBot?.environmentId === environmentId && history.savedThreadId === savedBot?.threadId);
  const bot = refused ? null : (confirmedBot ?? (waitingForConfirmation ? history.bot : savedBot));
  // The bot's shell is also read under a sheet over the chat, so a deleted bot releases it there.
  const sheetReadable = !!ownSheet && !!sessionStateResult && AsyncResult.isSuccess(sessionStateResult) &&
    sessionGrantsScope(sessionStateResult.value, AuthOrchestrationReadScope);
  const shellWatched = visible || (sheetReadable && ownSheet.coveringOwner !== null);
  const threadRef = useMemo(
    () => (shellWatched && bot ? scopeThreadRef(bot.environmentId, bot.threadId) : null),
    [shellWatched, bot],
  );
  const shell = useThreadShell(threadRef);
  const shellReadiness = useEnvironmentShellReadiness(
    shellWatched ? (bot?.environmentId ?? null) : null,
  );
  const seenBot = useRef<string | null>(null);
  useEffect(() => {
    if (!visible || !confirmedBot || shellReadiness.status !== "live") return;
    const key = `${confirmedBot.environmentId}:${confirmedBot.threadId}`;
    if (shell !== null && shell.deletedAt == null) {
      seenBot.current = key;
      return;
    }
    // A live snapshot can precede the bot-creation event. Re-ensure only a
    // deleted shell or a bot we already observed before it disappeared.
    if (shell?.deletedAt == null && seenBot.current !== key) return;
    const current = sessions.get(confirmedBot.environmentId);
    if (current?.machine.ensure.state === "confirmed") {
      seenBot.current = null;
      update(confirmedBot.environmentId, {
        ...current,
        bot: null,
        history: null,
        machine: retryGoatBotEnsure(current.machine),
      });
    }
  }, [visible, confirmedBot, shell, shellReadiness.status]);
  // The shell watch above stays on the main bot; a member's state comes from its profile.
  // A member answers only through its own environment's session.
  const memberActive =
    !refused && member !== null && member.state !== "deleted" && member.environmentId === environmentId;
  const memberThreadId = member?.sessionThreadId ?? null;
  // oxlint-disable-next-line goat/react-effect-budget -- Publish the member's state to the environment's send queue, which outlives this screen.
  useEffect(() => {
    if (environmentId !== null && memberThreadId !== null)
      markMobileGoatBotMember(environmentId, memberThreadId, memberActive);
  }, [environmentId, memberThreadId, memberActive]);
  // A chat tab (#4246) is the same bot on another thread: it shows, visits and sends there.
  const chatActive = !refused && (member === null || memberActive);
  // oxlint-disable-next-line goat/react-effect-budget -- Publish the open chat tab to the environment's send queue, as the member's thread above.
  useEffect(() => {
    if (environmentId !== null && chatThreadId !== null)
      markMobileGoatBotMember(environmentId, chatThreadId, chatActive);
  }, [environmentId, chatThreadId, chatActive]);
  const sessionTarget = refused || !mapped ? null : member === null ? bot : memberBotTarget(member, bot);
  const target =
    sessionTarget === null || chatThreadId === null
      ? sessionTarget
      : { ...sessionTarget, threadId: chatThreadId };
  // The sheet this chat presents names its route and the conversation it shows.
  const settingsOwnerId = goatBotSettingsOwnerId(
    ownSheet?.routeKey ?? "", target?.environmentId ?? null, target?.threadId ?? null, member?.botId,
  );
  // Observe the displayed member or tab as well as the main bot. These are local shell reads.
  const watchThread = visible || (sheetReadable && ownSheet.coveringOwner === settingsOwnerId);
  const watchedEnvironment = watchThread ? target?.environmentId ?? null : null;
  const watchedThread = watchThread ? target?.threadId ?? null : null;
  const watchedRef = useMemo(
    () => watchedEnvironment !== null && watchedThread !== null
      ? scopeThreadRef(watchedEnvironment, watchedThread) : null,
    [watchedEnvironment, watchedThread],
  );
  const watchedShell = useThreadShell(watchedRef);
  const { behindOwnSheet, historyError } = useGoatBotOwnSheetCover({
    thread: watchedRef,
    isRosterCurrent,
    focused: visible,
    ownerId: settingsOwnerId,
    coveringOwner: ownSheet?.coveringOwner ?? null,
    connectionKey,
    account: home.account ?? null,
    readable: sheetReadable && canOperate && target !== null && (member === null || memberActive) &&
      shell?.deletedAt == null && watchedShell?.deletedAt == null,
    hasShell: watchedShell !== null,
    shellLive: shellReadiness.status === "live",
  });
  const displayed = visible || behindOwnSheet;
  // The live roster already authorized the main preview. Let that same conversation paint
  // while the separate status check runs. Never substitute it for an action or outbox target.
  const firstRead = displayed && target === null && member === null && !requestedTaskId &&
    !chatThreadId && connected && canOperate && connectionKey !== null && !sessionPending &&
    (ensure.state === "idle" || ensure.state === "pending") &&
    route && main && routeStillLive(route, main.environmentId) ? main : null;
  const displayItems = useGoatBotTimelineVisibleTurnItems({
    environmentId: displayed ? (target?.environmentId ?? firstRead?.environmentId ?? null) : null,
    threadId: displayed ? (target?.threadId ?? firstRead?.sessionThreadId ?? null) : null,
  });
  const visibleTurnItems = firstRead ? NO_ITEMS : displayItems;
  // Where the conversation's history stands: "empty" before anything arrived, "synchronizing"
  // while a snapshot loads. Read for the same thread and lifetime as the items above.
  const historyEnvironmentId = displayed ? (target?.environmentId ?? null) : null;
  const historyThreadId = displayed ? (target?.threadId ?? null) : null;
  const historyRef = displayed ? watchedRef : null;
  // The shown conversation's thread: its running turn and the provider that turn runs on.
  const chatShell = displayed ? watchedShell : null;
  const historyProjection = useResidentThreadProjection(historyRef);
  const chatActivityRun = useMemo(
    () =>
      historyProjection &&
      Array.isArray(historyProjection.runs) &&
      Array.isArray(historyProjection.providerSessions)
        ? deriveThreadActivityRun(historyProjection)
        : null,
    [historyProjection],
  );
  const historyStatus = useAtomValue(
    historyRef === null ? NO_HISTORY_STATUS : environmentThreadDetails.statusAtom(historyRef),
  );
  const queue = session?.queue;
  const allPending = refused ? EMPTY_PENDING : (session?.pending ?? EMPTY_PENDING);
  // A GOAT 2 host can show a send's row before its receipt names the row's input id. The host's
  // projection of these same items records the send's key (its idempotency key), so the bubble
  // leaves on the render that shows the row.
  const hostShownKeys = useMemo(
    () =>
      goat2HostShownKeys(
        historyEnvironmentId,
        historyThreadId,
        allPending,
        visibleTurnItems,
        historyProjection,
      ),
    [historyEnvironmentId, historyThreadId, allPending, visibleTurnItems, historyProjection],
  );
  useEffect(() => {
    if (!visible || !queue || historyEnvironmentId !== environmentId) return;
    const keys = new Set<string>(hostShownKeys);
    for (const { item } of visibleTurnItems) {
      if (item.type !== "user_message") continue;
      const presentation = goatBotItemReaders.message(item);
      if (presentation?.requestKey) keys.add(presentation.requestKey);
      if (presentation?.clientKey) keys.add(presentation.clientKey);
    }
    queue.acknowledge(keys);
  }, [visible, queue, visibleTurnItems, hostShownKeys, historyEnvironmentId, environmentId]);
  // The bot's work list (its home sheet and known task ids) follows its own conversation, main
  // bot and members alike; a streaming answer does not refetch it.
  const workRevision = useMemo(
    () => (displayed ? goatBotWorkRevision(visibleTurnItems) : null),
    [displayed, visibleTurnItems],
  );
  const taskChips = useMobileTaskChips(visibleTurnItems, workRevision);
  const refreshThreads = threads.refresh;
  // oxlint-disable-next-line goat/react-effect-budget -- Refresh the bot's task list when its conversation's task records change.
  useEffect(() => {
    if (visible && workRevision !== null) refreshThreads();
  }, [visible, workRevision, refreshThreads]);
  const targetThreadId = target?.threadId ?? null;
  const pendingInputs = useMemo(
    () =>
      allPending.filter(
        (input) =>
          (input.threadId === undefined || input.threadId === targetThreadId) &&
          !hostShownKeys.has(input.clientKey),
      ),
    [allPending, targetThreadId, hostShownKeys],
  );
  const gt = useSafeGT();
  const visibleChatItems = useMemo(
    () => filterMobileBotTurnItems(visibleTurnItems),
    [visibleTurnItems],
  );
  // Only plain, settled messages can be shown without their interactive context.
  const preview = useMemo(() => firstRead && displayItems.every(({ item }) =>
    (item.type === "assistant_message" && !item.streaming && item.channel === undefined) ||
    (item.type === "user_message" && item.attachments.length === 0 && item.channel === undefined)
  ) ? filterMobileBotTurnItems(displayItems) : null, [firstRead, displayItems]);
  const rowItems = preview ?? visibleChatItems;
  const rowPending = !displayed || preview ? EMPTY_PENDING : pendingInputs;
  const rows = useMemo(
    () =>
      buildGoatBotTimeline({
        noticeLabels: {
          answered: gt("Answered"),
          update: gt("Update from another thread"),
          closed: gt("Question closed"),
        },
        visibleTurnItems: rowItems,
        pendingInputs: rowPending,
        readers: goatBotItemReaders,
        knownTaskIds,
        ...(taskId === undefined ? {} : { taskId }),
        // Work cards leave the chat only where the bot's work list can open every task.
        conversationOnly: supportsTaskThreads,
        // A question card sends its answer with the question, so the server's record decides.
        answerReferences: true,
      }),
    [rowItems, rowPending, taskId, knownTaskIds, supportsTaskThreads, gt],
  );
  const replyingSince = useMemo(
    () => goatBotReplyingSince({ visibleTurnItems: visibleChatItems, readers: goatBotItemReaders }),
    [visibleChatItems],
  );
  // Whether a reply streams is structure, so the held items name the replies still arriving.
  const streamingReplySources = useMemo(
    () =>
      new Map<string, string>(
        visibleTurnItems.flatMap(({ item, sourceThreadId }) =>
          item.type === "assistant_message" &&
          item.streaming &&
          item.text.trim().length > 0 &&
          !couldBeBotNoReplyPlaceholderPrefix(item.text) &&
          !isSuppressedMobileAssistantMessage(item.text, true)
            ? [[item.id, sourceThreadId] as const]
            : [],
        ),
      ),
    [visibleTurnItems],
  );
  const streamingReplyIds = useMemo(
    () => new Set<string>(streamingReplySources.keys()),
    [streamingReplySources],
  );
  const reading = useReplying(replyingSince, displayed);
  const turnsWaiting = useMemo(() => goatBotTurnsWaiting(visibleTurnItems), [visibleTurnItems]);
  const activityTask = useMemo(
    () => goatBotActivityTask({ visibleTurnItems, readers: goatBotItemReaders }),
    [visibleTurnItems],
  );
  const worker = activityTask?.chip.worker;
  // Thread keys carry no host, so remote work is never looked up locally.
  const workerRef = useMemo(
    () =>
      !displayed || worker === undefined || worker.host !== undefined
        ? null
        : scopeThreadRef(worker.environmentId, worker.threadId),
    [displayed, worker],
  );
  const workerShell = useThreadShell(workerRef);
  const workerProjection = useResidentThreadProjection(workerRef);
  const activity = displayed
    ? goatBotActivity({
        reading,
        task: activityTask,
        worker:
          workerRef === null
            ? null
            : { shell: workerShell?.source ?? null, projection: workerProjection },
      })
    : null;
  // The tasks GOAT Bot left running, for the chat's Active Work pill; recomputed only when the list or chips change.
  const activeWork = useMemo(() => mobileBotActiveWork(keptWork, taskChips), [keptWork, taskChips]);
  const liveStatus = deriveSessionLiveStatus({
    visible: displayed, chatShell, historyProjection, visibleTurnItems,
    streamingReplyCount: streamingReplyIds.size, reading,
    turnsWaitingCount: turnsWaiting.length, activeWork, activity, connected,
  });
  const resolved: GoatBotAvailability =
    !selection.supported && environment === null && savedEnvironmentId !== null
      ? { kind: "offline", environmentId: savedEnvironmentId }
      : resolveGoatBotAvailability({
          environments: selection.supported ? home.environments : environment ? [environment] : [],
          botRef: savedBot,
          ensure,
        });
  const refusedBy = refused
    ? (refusalSource.label ?? refusalSource.environmentId)
    : goatBotRefusedBy(resolved);
  const targetEnvironment =
    resolved.kind === "offline" || resolved.kind === "home_offline"
      ? home.environments.find((entry) => entry.environmentId === resolved.environmentId)
      : undefined;
  const transportConnecting =
    (resolved.kind === "offline" || resolved.kind === "home_offline") &&
    refusedBy === null &&
    targetEnvironment?.refused !== true &&
    targetEnvironment?.connecting === true;
  const permissionDenied =
    connected &&
    capable &&
    (taskInputRefused || (!sessionPending && (!canEnsure || !canIngest)));
  const availability: GoatBotAvailability["kind"] | "permission" =
    refusedBy !== null
      ? (resolved.kind === "home_offline" ? "home_offline" : "offline")
      : route === null || home.prefsLoading === true || transportConnecting
        ? "connecting"
        : permissionDenied && (resolved.kind === "ready" || resolved.kind === "connecting")
          ? "permission"
          : resolved.kind;
  const canSend =
    visible &&
    homeReady &&
    !taskInputRefused &&
    canSendToGoatBot(resolved, canOperate) &&
    confirmedBot !== null &&
    (member === null || memberActive);
  // Typing while connecting does not grant permission to send.
  const canType =
    canSend ||
    (visible &&
      !taskInputRefused &&
      (member === null || memberActive) &&
      refusedBy === null &&
      !permissionDenied &&
      (availability === "connecting" || (refreshingRoster && confirmedBot !== null) ||
        (resolved.kind === "ready" && (!homeReady || confirmedBot === null))));
  const sessionSendBot =
    confirmedBot === null || member === null ? confirmedBot : memberBotRef(member, confirmedBot);
  const sendBot =
    sessionSendBot === null || chatThreadId === null
      ? sessionSendBot
      : { ...sessionSendBot, threadId: chatThreadId };
  const attachmentSupport =
    capabilities?.goatBotAttachments === true && capabilities.attachmentUploads === true
      ? { maxUploadBytes: capabilities.fileAttachments?.maxUploadBytes ?? null }
      : null;
  // Invalidate event handlers from a previous connection, tab or task at commit,
  // before a delayed native submit can be mistaken for a new offline message.
  const sendThreadId = sendBot?.threadId;
  const sendOwner = useMemo(
    () => (canSend ? { connectionKey, sendThreadId, taskId, queue } : null),
    [canSend, connectionKey, sendThreadId, taskId, queue],
  );
  const liveOwner = useRef(sendOwner);
  useLayoutEffect(() => {
    liveOwner.current = sendOwner;
    return () => {
      liveOwner.current = null;
    };
  }, [sendOwner]);
  const onSend = useCallback(
    (
      text: string,
      attachments: ReadonlyArray<DraftComposerAttachment> = [],
      routeTo?: GoatBotRouteTo,
    ) => {
      if (!sendOwner || liveOwner.current !== sendOwner || !sendBot || isRosterCurrent?.() === false) return false;
      if (!text.trim() && attachments.length === 0) return false;
      if (!queue || !session) return false;
      if (selectedDestination.current?.connectionKey !== connectionKey ||
          !routeStillLive(session.route, sendBot.environmentId)) return false;
      // A message to another bot goes from this chat; it never answers this screen's task.
      if (routeTo !== undefined && (taskId || (route && !logicalBot(route.owner, routeTo.botId)))) return false;
      const key =
        routeTo === undefined
          ? queue.submit(text.trim(), sendBot, attachments, taskId ?? undefined)
          : queue.submit(text.trim(), sendBot, attachments, undefined, undefined, routeTo);
      session.retain(key, attachments);
      return true;
    },
    [sendOwner, liveOwner, sendBot, queue, session, taskId, connectionKey, route, selectedDestination, isRosterCurrent],
  );
  // Bot chat tabs (#4246): open, close or reopen one of a bot's chats on the bot's own computer.
  const onChatTab = useCallback(
    async (
      bot: Pick<BotProfile, "botId" | "environmentId">,
      action: MobileBotChatTabAction,
    ): Promise<{ readonly threadId: ThreadId } | { readonly error: string }> => {
      if (relayed || isRosterCurrent?.() === false || !localBotCommandsAllowed(bot.environmentId)) {
        return { error: gt("Unavailable") };
      }
      const result = await runAtomCommand(appAtomRegistry, channelEnvironment.botChatTab, {
        environmentId: bot.environmentId,
        input: { botId: bot.botId, clientRequestId: uuidv4(), action },
      });
      return result._tag === "Success"
        ? { threadId: (result.value as { readonly threadId: ThreadId }).threadId }
        : { error: botManageFailure(squashAtomCommandFailure(result)) };
    },
    [gt, relayed, isRosterCurrent],
  );
  const onAnswer = useCallback(
    (answer: string, answerTask?: ChannelTaskId, questionId?: ChannelQuestionId) => {
      if (!sendOwner || liveOwner.current !== sendOwner || !sendBot || !queue || !session) return false;
      if (isRosterCurrent?.() === false) return false;
      if (selectedDestination.current?.connectionKey !== connectionKey ||
          !routeStillLive(session.route, sendBot.environmentId)) return false;
      const target = answerTask ?? taskId ?? undefined;
      // A question id goes only with the task that asked it.
      const asked = answerTask === undefined ? undefined : questionId;
      session.retain(queue.submit(answer, sendBot, [], target, asked), []);
      return true;
    },
    [sendOwner, liveOwner, sendBot, queue, session, taskId, connectionKey, selectedDestination, isRosterCurrent],
  );
  const onRetryInput = useCallback(
    (key: string) => {
      if (sendOwner && liveOwner.current === sendOwner && isRosterCurrent?.() !== false) queue?.retry(key);
    },
    [sendOwner, queue, isRosterCurrent],
  );
  const onRetryAvailability = useCallback(() => {
    if (environmentId === null) return;
    const current = sessions.get(environmentId);
    if (mobileGoatBotWaitingForHome(current?.notHome ?? null, homeKey, settingsSnapshot)) return;
    if (current)
      update(environmentId, {
        ...current,
        bot: null,
        history: null,
        machine: retryGoatBotEnsure(current.machine),
      });
  }, [environmentId, homeKey, settingsSnapshot]);
  const resolveProposal = useMobileBotProposalDecision(
    connected && target?.environmentId === environmentId && capabilities?.goatBotProposals
      ? environmentId
      : null,
  );
  return {
    rows,
    previewTarget: preview ? firstRead : null,
    draftScope: route === undefined ? undefined : {
      account: home.account ?? null,
      owner: route ? JSON.stringify(expectedOwner(route.owner)) : null,
      logicalBot: logical ?? null,
    },
    ...(resolveProposal === undefined ? {} : { resolveProposal }),
    /**
     * The conversation's items the rows were built from, held through a reply's plain streamed
     * text (its row reads that live); empty while the chat is hidden.
     */
    visibleTurnItems,
    /** The history's server sends a thread's newest part, so GOAT Bot's steps may be read. */
    boundedSnapshots:
      (target ? configs.get(target.environmentId) : undefined)?.environment.capabilities
        .goatBotOpenAsks === true,
    supportsTaskThreads,
    /** The host opens, closes and reopens bot chat tabs (#4246). */
    chatTabsSupported: !relayed && capabilities?.goatBotChatTabs === true,
    relayed,
    onChatTab,
    /**
     * Home can list this chat's work now: connected, or offline with the list last read here for
     * this computer and bot. Opened offline before any read, Home has nothing to list it from.
     */
    homeListsWork: connected || keptTaskIds !== null,
    /** The work list behind homeListsWork, kept per computer and bot, for Home to list offline. */
    keptWork,
    /** The bot's computer that Home and task screens read, for the main bot and members, is up. */
    homeConnected: connected,
    /** Changes when a task record in the conversation changes; null while the chat is hidden. */
    workRevision,
    /** The newest chip of each task in the conversation, kept across streamed tokens. */
    taskChips,
    /** The environment of the bot whose history is shown; before a move confirms, the old one. */
    historyEnvironmentId: target?.environmentId ?? null,
    /** The owner the chat's settings sheet presents under, and whether it keeps the chat drawn now. */
    settingsOwnerId,
    behindOwnSheet,
    /** The conversation shown: the member's own, else the main bot's. */
    threadId: target?.threadId ?? null,
    /** The shown conversation's thread shell (running turn, its model); null until known. */
    chatShell,
    /** The shown conversation's derived activity run (carries turnEnded); null until resident. */
    chatActivityRun,
    /** Where a message goes now; null until this connection confirms the bot, unlike the history. */
    sendEnvironmentId: sendBot?.environmentId ?? null,
    sendThreadId: sendBot?.threadId ?? null,
    /** Bot replies still arriving, by row id. */
    streamingReplyIds,
    /** The source thread of each reply still arriving, by row id, where its row reads its live text. */
    streamingReplySources,
    /**
     * The conversation shows nothing yet because its history is still arriving from a connected
     * computer; the chat says it is loading instead of calling itself empty. Offline nothing more
     * arrives, a failed read arrives no more than that, and rows already shown are never hidden
     * behind it.
     */
    historyLoading:
      connected &&
      historyRef !== null &&
      rows.length === 0 &&
      historyError === null &&
      (historyStatus === "empty" || historyStatus === "synchronizing"),
    /** Cached rows are already visible while live history catch-up is synchronizing after reconnect. */
    historySyncing:
      connected &&
      historyRef !== null &&
      rows.length > 0 &&
      historyError === null &&
      historyStatus === "synchronizing",
    /** The connected computer failed to send the conversation and nothing of it is shown. */
    historyFailed: connected && historyRef !== null && rows.length === 0 && historyError !== null,
    replyingSince,
    activity,
    liveStatus,
    /** The tasks GOAT Bot left running (Active Work pill), each once. */
    activeWork,
    /** The bot's own turns asking a question in this chat, which the task list never shows. */
    turnsWaiting,
    canSend,
    canType,
    sendGeneration: canSend ? connectionKey : null,
    /** Null when this server's GOAT Bot cannot take files. */
    attachmentSupport,
    availability,
    homeKnown: resolved.kind === "home_offline" ? resolved.known : false,
    homeLabel: resolved.kind === "home_offline" ? resolved.label : null,
    /** The listed computer GOAT Bot waits on, when it refused this device; otherwise null. */
    refusedBy,
    error:
      ensure.state === "failed"
        ? (ensure.message ?? null)
        : member !== null && environmentId !== null && member.environmentId !== environmentId
          ? member.name + " runs on another computer."
          : null,
    onSend,
    onAnswer,
    onRetryInput,
    onDiscardInput: (key: string) => queue?.discard(key),
    onRetryAvailability,
  };
}
