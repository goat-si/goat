import {
  AuthOrchestrationOperateScope,
  RuntimeRequestId,
  type ModelSelection,
  type OrchestrationV2ThreadProjection,
  type ServerConfig,
} from "@goat2/contracts";
import type { DraftComposerImageAttachment } from "../lib/composerImages";
import type { PendingThreadRequests } from "@goat2/client-runtime/state/thread-requests";
import { AsyncResult, type Atom } from "effect/reactivity";
import * as Cause from "effect/Cause";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  hasThreadShell: true,
  grantedEnvironments: new Set<string>(),
  connectionState: "connected",
  refused: false,
  draft: {
    text: "Keep my draft",
    attachments: [] as DraftComposerImageAttachment[],
    modelSelection: undefined as ModelSelection | undefined,
  },
  serverConfig: null as ServerConfig | null,
  projection: null as OrchestrationV2ThreadProjection | null,
  pendingRequests: { approvals: [], userInputs: [] } as PendingThreadRequests,
  enqueue: vi.fn(async () => undefined),
  compactModel: null as string | null,
  compactDueAt: "",
  sideChat: vi.fn(async (_input: { readonly text: string }) => false),
  clearDraft: vi.fn(),
  approve: vi.fn(),
  answer: vi.fn(),
  feedback: vi.fn(),
  setRuntimeMode: vi.fn(),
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
    source: { botSession: false, botId: "mapped" },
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
vi.mock("@goat2/client-runtime/state/context-window", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat2/client-runtime/state/context-window")>()),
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
vi.mock("react-native", () => ({ Alert: { alert: vi.fn() } }));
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
    hasThreadShell: state.hasThreadShell,
    selectedThread: state.thread,
    selectedThreadCreation: null,
    selectedEnvironmentRuntime: {
      connectionState: state.connectionState,
      connectionRefused: state.refused,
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

import { mobilePoolObserver } from "../features/goat-bot/mobilePoolOwner";
import { useThreadComposerState } from "./use-thread-composer-state";
import { applyThreadEvent, emptyThreadState, projectGoat2Thread } from "../../../../packages/client-runtime/src/goat2/threadProjection.ts";

beforeEach(() => {
  state.grantedEnvironments = new Set(["primary"]);
  state.connectionState = "connected";
  state.refused = false;
  state.draft = { text: "Keep my draft", attachments: [], modelSelection: undefined };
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
  state.grantedEnvironments.add("secondary");
});

function composerPool() {
  const session = mobilePoolObserver("secondary");
  session.hello("secondary");
  const owner = { clusterId: "cluster", nodeId: "secondary", generation: "1", rosterRevision: "2" };
  const poolOwner = { ...owner, v: 1 as const, phase: "ready" as const, roster: { "origin/goat": "mapped" } };
  const since = "2026-12-17T00:00:00.000Z";
  const status = {
    type: "host_status" as const, subId: "status", poolOwner,
    pressure: { level: "ok", since, reasons: [], loadPerCore: null, eventLoopDelayMs: null },
    disk: { level: "ok", since, availableBytes: 100, totalBytes: 200 },
    admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
  };
  return { session, status, owner };
}

it.each(["1", undefined])("pins the detail-only composer reading %s before async work", async generation => {
  const { session, status, owner } = composerPool();
  const { poolOwner, ...standalone } = status;
  session.status(generation ? status : standalone);
  session.apply();
  state.hasThreadShell = false;
  try {
    state.sideChat.mockImplementationOnce(async () => {
      session.status({ ...status, poolOwner: { ...poolOwner, generation: "2" } });
      return false;
    });
    await useThreadComposerState().onSendMessage();
    expect(state.enqueue).toHaveBeenCalledWith(expect.objectContaining({
      poolOwnerAtEnqueue: generation ? owner : undefined,
      classificationUnknown: true,
    }));
    expect(state.enqueue).not.toHaveBeenCalledWith(expect.objectContaining({ botSession: true }));
  } finally {
    state.hasThreadShell = true;
    session.close();
  }
});

it("pins a Hub chat before async composer work and keeps the draft when the Hub is unavailable", async () => {
  const { session, status, owner } = composerPool();
  const { poolOwner } = status;
  session.status(status);
  session.apply();
  state.thread.source.botSession = true;
  state.pendingRequests = { approvals: [], userInputs: [] };
  try {
    state.sideChat.mockImplementationOnce(async () => {
      session.status({ ...status, poolOwner: { ...poolOwner, generation: "2" } });
      return false;
    });
    await useThreadComposerState().onSendMessage();
    expect(state.enqueue).toHaveBeenCalledWith(expect.objectContaining({ botSession: true, poolOwnerAtEnqueue: owner }));
    session.status(null);
    vi.clearAllMocks();
    await useThreadComposerState().onSendMessage();
    expect(state.composerError).toHaveBeenCalledWith(expect.any(String),
      "The Hub or its bot list changed or is unavailable. Reopen the chat before sending.");
    expect(state.enqueue).not.toHaveBeenCalled();
    expect(state.clearDraft).not.toHaveBeenCalled();
    state.thread.source.botSession = false;
    await useThreadComposerState().onSendMessage();
    expect(state.enqueue).toHaveBeenCalledOnce();
    expect(state.enqueue).toHaveBeenCalledWith(expect.objectContaining({ botSession: false }));
  } finally {
    state.thread.source.botSession = false;
    session.close();
  }
});

describe("GOAT 2 running composer", () => {
  function projection(mode: "steer" | "followup" | "collect") {
    let thread = emptyThreadState("thread");
    const apply = (line: Parameters<typeof applyThreadEvent>[1]["line"]) => {
      thread = applyThreadEvent(thread, { type: "thread_event", subId: "s", threadId: "thread", line });
    };
    apply({ v: 1, seq: 1, at: "2026-09-05T00:00:00Z", type: "thread.created", kind: mode === "steer" ? "human" : "bot", title: "Thread", projectId: "project", botId: null, parent: null, engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5.4" }, runtimeMode: "full-access", cwd: "/repo" }, followUpMode: mode });
    apply({ v: 1, seq: 2, at: "2026-09-05T00:00:00Z", type: "run.started", runId: "run", inputIds: [], generation: 1, engineRef: null });
    return projectGoat2Thread(thread, { environmentId: "secondary" });
  }

  it.each([["steer", undefined, "steer"], ["steer", "queue", "queue"], ["followup", undefined, "queue"], ["followup", "steer", "steer"]] as const)(
    "uses %s card mode and %s override for %s delivery",
    async (mode, override, expected) => {
      state.pendingRequests = { approvals: [], userInputs: [] };
      state.projection = projection(mode);
      const composer = useThreadComposerState();
      expect(composer.canSteerActiveTurn).toBe(true);
      await composer.onSendMessage(override);
      expect(state.enqueue).toHaveBeenCalledWith(expect.objectContaining({ dispatchMode: expected }));
    },
  );

  it("leaves a collect-mode default to the host adapter", async () => {
    state.pendingRequests = { approvals: [], userInputs: [] };
    state.projection = projection("collect");
    await useThreadComposerState().onSendMessage();
    expect(state.enqueue).toHaveBeenCalledWith(expect.not.objectContaining({ dispatchMode: expect.anything() }));
  });
});

// goat#3687: a message sent while an approval is pending redirects the agent by declining the
// approval. When that message also changes the access mode, the phone saves the mode first, as
// web does since goat#3558: a refusal declines nothing and keeps the draft. The save runs only on
// the decline path, so the screen calls it after its feedback branch and its early returns.
describe("a redirect that changes the access mode", () => {
  const refusal = "The turn is running; changing its access mode would end it.";
  // ThreadDetailScreen's decline path: save the mode, then decline.
  const declineAfterSave = (onDecline: () => void = () => {}) =>
    vi.fn(async (_text: string, _attached: boolean, saveMode: () => Promise<boolean>) => {
      if (!(await saveMode())) return false;
      onDecline();
      return true as const;
    });

  it("opens a side chat while leaving a pending approval alone", async () => {
    state.draft = { ...state.draft, text: "/side question" };
    state.sideChat.mockResolvedValue(true);
    const decline = declineAfterSave();
    expect(await useThreadComposerState().onSendMessage(undefined, decline)).toBeNull();
    expect(state.sideChat).toHaveBeenCalledWith(
      expect.objectContaining({ text: "/side question" }),
    );
    expect(decline).not.toHaveBeenCalled();
    expect(state.pendingRequests.approvals).toHaveLength(1);
  });

  it("declines nothing and keeps the draft when the server refuses the mode change", async () => {
    state.draft = { ...state.draft, runtimeMode: "approval-required" } as typeof state.draft;
    state.setRuntimeMode.mockResolvedValue(AsyncResult.failure(Cause.fail(new Error(refusal))));
    const declined = vi.fn();
    const decline = declineAfterSave(declined);
    expect(await useThreadComposerState().onSendMessage(undefined, decline)).toBeNull();
    expect(state.setRuntimeMode).toHaveBeenCalledWith({
      environmentId: "secondary",
      input: {
        commandId: "command:runtime-mode",
        threadId: "thread",
        runtimeMode: "approval-required",
        createdAt: "2026-09-05T00:00:00.000Z",
      },
    });
    expect(declined).not.toHaveBeenCalled();
    expect(state.enqueue).not.toHaveBeenCalled();
    expect(state.clearDraft).not.toHaveBeenCalled();
    expect(state.composerError).toHaveBeenCalledWith("secondary:thread", refusal);
  });

  it("saves the mode, then declines, then sends", async () => {
    state.draft = { ...state.draft, runtimeMode: "approval-required" } as typeof state.draft;
    const events: string[] = [];
    state.setRuntimeMode.mockImplementation(async () => {
      events.push("mode");
      return AsyncResult.success(undefined);
    });
    state.enqueue.mockImplementation(async () => {
      events.push("send");
    });
    const decline = declineAfterSave(() => events.push("decline"));
    expect(await useThreadComposerState().onSendMessage(undefined, decline)).toBe("message");
    expect(events).toEqual(["mode", "decline", "send"]);
    // The outbox's own settings step reuses this command id, so the server applies it once.
    expect(state.enqueue).toHaveBeenCalledWith(
      expect.objectContaining({ commandId: "command", runtimeMode: "approval-required" }),
    );
  });

  it("declines and sends as before when the mode does not change", async () => {
    const decline = declineAfterSave();
    expect(await useThreadComposerState().onSendMessage(undefined, decline)).toBe("message");
    expect(state.setRuntimeMode).not.toHaveBeenCalled();
    expect(decline).toHaveBeenCalledOnce();
    expect(state.enqueue).toHaveBeenCalledOnce();
  });

  it("sends approval feedback and saves nothing when the approval takes feedback", async () => {
    // Claude takes a reply to most approvals as feedback; the screen sends it and declines nothing.
    state.draft = { ...state.draft, runtimeMode: "approval-required" } as typeof state.draft;
    const feedback = vi.fn(async () => "responded" as const);
    expect(await useThreadComposerState().onSendMessage(undefined, feedback)).toBeNull();
    expect(feedback).toHaveBeenCalledOnce();
    expect(state.setRuntimeMode).not.toHaveBeenCalled();
    expect(state.composerError).not.toHaveBeenCalled();
    expect(state.enqueue).not.toHaveBeenCalled();
    expect(state.clearDraft).toHaveBeenCalledOnce();
  });
});

it("keeps a draft out of the offline queue when the machine refused this phone", async () => {
  state.connectionState = "reconnecting";
  state.refused = true;
  state.grantedEnvironments.delete("secondary");
  await useThreadComposerState().onSendMessage();
  expect(state.enqueue).not.toHaveBeenCalled();
  expect(state.clearDraft).not.toHaveBeenCalled();
});
