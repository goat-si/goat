import {
  AuthOrchestrationOperateScope,
  RuntimeRequestId,
  type ModelSelection,
  type OrchestrationV2ThreadProjection,
  type ServerConfig,
} from "@goat/contracts";
import type { DraftComposerImageAttachment } from "../lib/composerImages";
import type { PendingThreadRequests } from "@goat/client-runtime/state/thread-requests";
import * as Cause from "effect/Cause";
import { AsyncResult, type Atom } from "effect/reactivity";
import { beforeEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  grantedEnvironments: new Set<string>(),
  connectionState: "connected",
  creation: null as null | { message: unknown },
  draft: {
    text: "Keep my draft",
    attachments: [] as DraftComposerImageAttachment[],
    modelSelection: undefined as ModelSelection | undefined,
    interactionMode: undefined as "plan" | "default" | undefined,
  },
  serverConfig: null as ServerConfig | null,
  projection: null as OrchestrationV2ThreadProjection | null,
  pendingRequests: { approvals: [], userInputs: [] } as PendingThreadRequests,
  enqueue: vi.fn(async (_message: unknown) => undefined),
  compactModel: null as string | null,
  compactDueAt: "",
  sideChat: vi.fn(async (_input: { readonly text: string }) => false),
  clearDraft: vi.fn(),
  approve: vi.fn(),
  answer: vi.fn(),
  feedback: vi.fn(),
  setRuntimeMode: vi.fn(),
  setInteractionMode: vi.fn(),
  alert: vi.fn(),
  composerError: vi.fn(),
  updateSettings: vi.fn(),
  question: {
    id: "language",
    header: "Language",
    question: "Which language?",
    options: [{ label: "TypeScript", description: "Use the existing code" }],
    multiSelect: false,
  },
  thread: {
    id: "thread",
    environmentId: "secondary",
    projectId: "project",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
    runtimeMode: "full-access",
    interactionMode: "default",
    runtime: null,
    latestRun: null,
  },
}));

vi.mock("react", () => ({
  // useSafeGT reads its context through use(); the default context is the English translator.
  createContext: <A>(value: A) => ({ value }),
  use: <A>(context: { value: A }) => context.value,
  useCallback: <A>(callback: A) => callback,
  useEffect: () => {},
  useLayoutEffect: () => {},
  useRef: <A>(current: A) => ({ current }),
  useMemo: <A>(factory: () => A) => factory(),
  useState: <A>(initial: A | (() => A)) => [
    typeof initial === "function" ? (initial as () => A)() : initial,
    vi.fn(),
  ],
}));
vi.mock("expo-crypto", () => ({ randomUUID: () => "uuid" }));
vi.mock("@goat/client-runtime/state/context-window", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat/client-runtime/state/context-window")>()),
  compactBeforeSendTokens: (input: { readonly selection: ModelSelection; readonly now: string }) =>
    input.selection.model === state.compactModel && input.now >= state.compactDueAt
      ? 248_000
      : null,
}));
vi.mock("../lib/clock", () => ({ useNowMinuteMs: () => 0 }));
vi.mock("../lib/attachmentUpload", () => ({ prepareTurnAttachments: vi.fn() }));
vi.mock("../lib/uuid", () => ({ uuidv4: () => "uuid" }));
vi.mock("../features/threads/useSideChatCommand", () => ({
  useSideChatCommand: () => state.sideChat,
}));
vi.mock("./queued-run-edit", () => ({
  useQueuedRunEdit: () => null,
  getQueuedRunEdit: () => null,
}));
vi.mock("./preferences", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return { mobilePreferencesAtom: Atom.make(AsyncResult.success({})) };
});
vi.mock("react-native", () => ({ Alert: { alert: state.alert } }));
const planSwitch = vi.hoisted(() => ({ on: false }));
vi.mock("@goat/client-runtime/goat2/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return planSwitch.on;
  },
}));
vi.mock("@effect/atom-react", async () => {
  const { appAtomRegistry } = await import("./atom-registry");
  return { useAtomValue: <A>(atom: Atom.Atom<A>) => appAtomRegistry.get(atom) };
});
vi.mock("./entities", () => ({ useServerConfigs: () => new Map() }));
vi.mock("./session", () => ({
  readEnvironmentScope: (environmentId: string, scope: string) =>
    scope === AuthOrchestrationOperateScope && state.grantedEnvironments.has(environmentId),
}));
vi.mock("./use-thread-selection", () => ({
  useThreadSelection: () => ({
    selectedThread: state.thread,
    selectedThreadCreation: state.creation,
    selectedEnvironmentRuntime: {
      connectionState: state.connectionState,
      serverConfig: state.serverConfig,
    },
  }),
}));
vi.mock("./use-thread-detail", () => ({
  useSelectedThreadProjection: () =>
    state.projection === null ? null : { projection: state.projection },
  useSelectedThreadVisibleTurnItems: () => [],
  useSelectedThreadPendingRequests: () => state.pendingRequests,
}));
vi.mock("./use-atom-command", () => ({ useAtomCommand: <A>(command: A) => command }));
vi.mock("./threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentThreadDetails: {
      queueWorkflowAtom: () => Atom.make(null),
      checkpointSummariesAtom: () => Atom.make([]),
      sequenceAtom: () => Atom.make(0),
      pendingRequestsAtom: () => Atom.make(state.pendingRequests),
    },
    threadEnvironment: {
      respondToApproval: state.approve,
      respondToUserInput: state.answer,
      uploadFeedback: state.feedback,
      setRuntimeMode: state.setRuntimeMode,
      setInteractionMode: state.setInteractionMode,
    },
  };
});
vi.mock("./use-thread-outbox", async () => {
  const { Atom } = await import("effect/reactivity");
  return { dispatchingQueuedMessageIdAtom: Atom.make(null), useThreadOutboxMessages: () => ({}) };
});
vi.mock("./thread-outbox", () => ({ enqueueThreadOutboxMessage: state.enqueue }));
vi.mock("./composer-attachment-uploads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    composerAttachmentUploadsAtom: Atom.make({}),
    composerAttachmentUploadBlockReason: () => null,
    composerAttachmentsStillUploading: () => false,
  };
});
vi.mock("./use-composer-drafts", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    composerDraftsAtom: Atom.make({}),
    composerContextImportsAtom: Atom.make({}),
    getComposerDraftSnapshot: () => state.draft,
    clearComposerDraftContent: state.clearDraft,
    clearComposerDraft: state.clearDraft,
    setComposerDraftText: (_key: string, text: string) => {
      state.draft.text = text;
    },
    updateComposerDraftSettings: state.updateSettings,
    ensureComposerDraftsLoaded: () => {},
    scheduleUnusedComposerAttachmentCleanup: () => {},
    appendComposerDraftAttachments: vi.fn(),
    appendComposerDraftText: vi.fn(),
    mergeComposerDraftContent: vi.fn(),
    removeComposerDraftAttachment: vi.fn(),
    useComposerDraft: () => state.draft,
    useComposerDraftSettings: () => state.draft,
    questionAttachmentDraftsAtom: () => Atom.make({}),
  };
});
vi.mock("../lib/composerImages", () => ({
  convertPastedImagesToAttachments: vi.fn(),
  pasteComposerClipboard: vi.fn(),
  pickComposerFiles: vi.fn(),
  pickComposerMedia: vi.fn(),
}));
vi.mock("../lib/commandMetadata", () => ({
  makeQueuedMessageMetadata: () => ({
    messageId: "message",
    commandId: "command",
    createdAt: "2026-09-05T00:00:00.000Z",
  }),
}));
vi.mock("../lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: vi.fn() }));
vi.mock("./use-remote-environment-registry", () => ({ setPendingConnectionError: vi.fn() }));
vi.mock("./thread-composer-error", () => ({
  clearThreadComposerError: vi.fn(),
  setThreadComposerError: state.composerError,
}));

import { useThreadComposerState } from "./use-thread-composer-state";

beforeEach(() => {
  planSwitch.on = false;
  state.grantedEnvironments = new Set(["primary"]);
  state.connectionState = "connected";
  state.creation = null;
  state.draft = { text: "Keep my draft", attachments: [], modelSelection: undefined, interactionMode: undefined };
  state.compactModel = null;
  state.compactDueAt = "";
  state.projection = null;
  state.serverConfig = {
    providers: [{ instanceId: "codex", driver: "codex", enabled: true }],
    environment: { capabilities: {} },
  } as unknown as ServerConfig;
  state.pendingRequests = {
    approvals: [
      {
        requestId: RuntimeRequestId.make("approval"),
        requestKind: "command",
        createdAt: "2026-09-05T00:00:00.000Z",
        responseCapability: "live",
      },
    ],
    userInputs: [],
  };
  vi.clearAllMocks();
  state.sideChat.mockReset().mockResolvedValue(false);
  state.approve.mockResolvedValue(AsyncResult.success(undefined));
  state.answer.mockResolvedValue(AsyncResult.success(undefined));
  state.feedback.mockResolvedValue(AsyncResult.success({ feedbackId: "feedback" }));
  state.setRuntimeMode.mockResolvedValue(AsyncResult.success(undefined));
  state.setInteractionMode.mockResolvedValue(AsyncResult.success(undefined));
  state.grantedEnvironments.add("secondary");
});

it("keeps the first message attachment while its server projection is missing", () => {
  const attachment = {
    id: "image-1",
    type: "image",
    name: "image.png",
    mimeType: "image/png",
    sizeBytes: 3,
    dataUrl: "data:image/png;base64,AQID",
    previewUri: "data:image/png;base64,AQID",
  };
  state.creation = {
    message: {
      environmentId: "secondary",
      threadId: "thread",
      messageId: "first",
      commandId: "command-first",
      text: "hello",
      createdAt: "2026-09-05T00:00:00.000Z",
      attachments: [attachment],
      creation: { projectId: "project", workspaceMode: "local", branch: null, worktreePath: null },
    },
  };
  const message = useThreadComposerState().selectedThreadFeed.find((entry) => entry.id === "first");
  expect(message).toMatchObject({ pendingMessage: { attachments: [attachment] } });
});


it("saves a thread mode change immediately and clears the draft override after success", async () => {
  planSwitch.on = true;
  state.serverConfig = { providers: [{ instanceId: "codex", showInteractionModeToggle: true }], environment: { capabilities: {} } } as unknown as ServerConfig;
  useThreadComposerState().onUpdateInteractionMode("plan");
  expect(state.setInteractionMode).toHaveBeenCalledWith({ environmentId: "secondary", input: expect.objectContaining({ threadId: "thread", interactionMode: "plan" }) });
  await Promise.resolve();
  expect(state.updateSettings).toHaveBeenCalledWith(expect.any(String), { interactionMode: undefined });
});

it("shows a mode refusal and clears the draft override", async () => {
  planSwitch.on = true;
  state.serverConfig = { providers: [{ instanceId: "codex", showInteractionModeToggle: true }], environment: { capabilities: {} } } as unknown as ServerConfig;
  state.setInteractionMode.mockResolvedValue(AsyncResult.failure(Cause.fail(new Error("Plan mode isn't available for this engine on the connected machine."))));
  useThreadComposerState().onUpdateInteractionMode("plan");
  await Promise.resolve();
  expect(state.updateSettings).toHaveBeenCalledWith(expect.any(String), { interactionMode: undefined });
  expect(state.alert).toHaveBeenCalledWith("Mode not changed", expect.stringContaining("Plan mode isn't available"));
});


it("uses the host mode for an existing thread with a stale Plan draft", async () => {
  state.draft.interactionMode = "plan";
  const composer = useThreadComposerState();
  expect(composer.interactionMode).toBe("default");
  await composer.onSendMessage();
  expect(state.enqueue).toHaveBeenCalledOnce();
  expect(state.enqueue.mock.calls[0]?.[0]).not.toHaveProperty("interactionMode");
});

it("mirrors a host Plan thread with no toggle (default while Plan mode is off) and sends without changing it", async () => {
  Object.assign(state.thread, { interactionMode: "plan" });
  try {
    for (const on of [false, true]) {
      planSwitch.on = on;
      state.enqueue.mockClear();
      const composer = useThreadComposerState();
      expect(composer.interactionMode).toBe(on ? "plan" : "default");
      await composer.onSendMessage();
      expect(state.enqueue).toHaveBeenCalledOnce();
      expect(state.enqueue.mock.calls[0]?.[0]).not.toHaveProperty("interactionMode");
      expect(state.setInteractionMode).not.toHaveBeenCalled();
    }
  } finally {
    Object.assign(state.thread, { interactionMode: "default" });
  }
});

it("refuses a mode change visibly when the target has no operate grant", async () => {
  planSwitch.on = true;
  state.serverConfig = { providers: [{ instanceId: "codex", showInteractionModeToggle: true }], environment: { capabilities: {} } } as unknown as ServerConfig;
  state.grantedEnvironments.delete("secondary");
  useThreadComposerState().onUpdateInteractionMode("plan");
  expect(state.setInteractionMode).not.toHaveBeenCalled();
  expect(state.alert).toHaveBeenCalledWith("Mode not changed", expect.any(String));
});

it("changes no thread mode and shows nothing while Plan mode is off, even for a provider that supports Plan", async () => {
  state.serverConfig = { providers: [{ instanceId: "codex", showInteractionModeToggle: true }], environment: { capabilities: {} } } as unknown as ServerConfig;
  useThreadComposerState().onUpdateInteractionMode("plan");
  await Promise.resolve();
  expect(state.setInteractionMode).not.toHaveBeenCalled();
  expect(state.alert).not.toHaveBeenCalled();
  expect(state.updateSettings).not.toHaveBeenCalledWith(expect.anything(), expect.objectContaining({ interactionMode: "plan" }));
});
