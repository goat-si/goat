// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, it, vi } from "vite-plus/test";
import { NewTaskDraftScreen } from "./NewTaskDraftScreen";

const mocks = vi.hoisted(() => ({
  start: vi.fn(),
  alert: vi.fn(),
  prepareFleetStartAttachments: vi.fn(),
  clearDraft: vi.fn(),
  cleanupUnused: vi.fn(),
  buildFleetThreadStart: vi.fn(),
  draft: {
    text: "",
    attachments: [
      {
        id: "img-1",
        type: "image" as const,
        name: "shot.png",
        mimeType: "image/png",
        sizeBytes: 128,
        fileUri: "file:///tmp/shot.png",
      },
    ],
  },
}));

vi.mock("react-native", async () => ({
  ...(await import("../terminal/rnDomTestDoubles.test-support")),
  Platform: { OS: "ios" },
  TextInput: () => null,
  Alert: { alert: vi.fn() },
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("react-native-keyboard-controller", () => ({}));
vi.mock("@react-navigation/native", () => ({
  CommonActions: { setParams: vi.fn() },
  StackActions: { replace: vi.fn() },
  useNavigation: () => ({ dispatch: vi.fn(), navigate: vi.fn() }),
  useIsFocused: () => true,
  usePreventRemove: vi.fn(),
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => ({}) }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.start }));
vi.mock("../../state/entities", () => ({
  useProjects: () => [],
  useEnvironmentServerConfig: () => null,
}));
vi.mock("../../state/session", () => ({
  readEnvironmentScope: () => true,
  useEnvironmentScope: () => true,
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: mocks.alert }));
vi.mock("../../components/ui/AppBar", () => ({}));
vi.mock("../../components/ui/AppText", async () => ({
  AppText: (await import("../terminal/rnDomTestDoubles.test-support")).Text,
}));
vi.mock("../../components/ComposerEditor", () => ({}));
vi.mock("../../components/ComposerToolbar", () => ({ ComposerInlineControl: () => null }));
vi.mock("../../components/ui/ScreenScrollView", () => ({}));
vi.mock("../../native/NativeScrollViewMarker", () => ({}));
vi.mock("../../native/native-glass", () => ({}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "id" }));
let nextCommandSeq = 0;
vi.mock("../../lib/commandMetadata", () => ({
  makeTurnCommandMetadata: () => {
    nextCommandSeq += 1;
    return {
      threadId: `draft-${nextCommandSeq}`,
      commandId: `cmd-${nextCommandSeq}`,
      messageId: `msg-${nextCommandSeq}`,
      createdAt: "2026-12-18T00:00:00Z",
    };
  },
}));
vi.mock("../../lib/useThreadContextHosts", () => ({ useThreadContextHosts: () => [] }));
vi.mock("../../lib/modelOptions", () => ({
  isModelSelectionUnavailable: () => false,
  resolveSelectableModelSelection: () => null,
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => ({}) } }));
vi.mock("../../state/projectClones", () => ({ useProjectClone: () => null }));
vi.mock("../../state/projects", () => ({ projectEnvironment: {} }));
vi.mock("../../state/server", () => ({}));
vi.mock("../../state/threads", () => ({ threadEnvironment: { startTurn: "start" } }));
vi.mock("../../state/sourceControl", () => ({ sourceControlEnvironment: {} }));
vi.mock("../../state/thread-outbox", () => ({}));
vi.mock("../../state/use-composer-attachment-actions", () => ({ useComposerAttachmentActions: () => ({}) }));
vi.mock("../../state/composerDraftOperations", () => ({ abortComposerDraftOperations: vi.fn() }));
vi.mock("../../state/lastExecutionMachine", () => ({ rememberExecutionMachine: vi.fn() }));
vi.mock("../../state/use-composer-drafts", () => ({
  composerContextImportsAtom: {},
  getComposerDraftSnapshot: () => mocks.draft,
  clearComposerDraftContent: mocks.clearDraft,
  scheduleUnusedComposerAttachmentCleanup: mocks.cleanupUnused,
}));
vi.mock("../../state/composer-attachment-uploads", () => ({
  composerAttachmentUploadsAtom: {},
  composerAttachmentUploadBlockReason: () => null,
  composerAttachmentsStillUploading: () => false,
  prepareFleetStartAttachments: mocks.prepareFleetStartAttachments,
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnections: () => ({}),
  useRemoteEnvironmentRuntime: () => ({ connectionState: "connected" }),
}));
vi.mock("../workspace/useAndroidWorkspaceNavigation", () => ({ useWorkspaceBackNavigation: vi.fn() }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({ useHardwareKeyboardCommand: vi.fn() }));
vi.mock("../sharing/IncomingShareProvider", () => ({ useIncomingShare: () => ({ pendingShare: null }) }));
vi.mock("./DraftEnvironmentControl", () => ({ DraftEnvironmentControl: () => null }));
vi.mock("./DraftCompactContextControls", () => ({}));
vi.mock("./DraftThreadHeader", () => ({ DraftThreadHeader: () => null }));
vi.mock("./NewTaskWorkspaceIcon", () => ({}));
vi.mock("./ProjectCloneBanner", () => ({}));
vi.mock("./useRememberThreadProject", () => ({ useRememberThreadProject: vi.fn() }));
vi.mock("./use-initial-new-task-project", () => ({ useInitialNewTaskProject: vi.fn() }));
vi.mock("./draft-thread-shell", () => ({ draftThreadShell: () => ({}) }));
vi.mock("./ThreadScreenHost", () => ({
  ThreadScreenBinding: ({ onSendMessage }: { onSendMessage: () => void }) => (
    <button onClick={onSendMessage}>Send</button>
  ),
}));
vi.mock("./use-new-task-fleet", () => ({ useNewTaskProjects: () => [] }));
vi.mock("./new-task-flow-provider", () => ({
  useNewTaskFlow: () => ({
    projectScopes: [],
    environments: [],
    attachments: mocks.draft.attachments,
    fleetTarget: {
      environmentId: "goat2-fleet-remote:studio:cloud",
      transportEnvironmentId: "studio",
      machine: { nodeId: "cloud", name: "Cloud" },
      label: "Cloud",
      status: "online",
    },
    selectedProject: { id: "repo", environmentId: "goat2-fleet-remote:studio:cloud", title: "Repo" },
    selectedModel: { instanceId: "codex", model: "example" },
    draftKey: "draft",
    availableBranches: [],
    workspaceMode: "local",
    loadBranches: vi.fn(),
    resolveWorkspaceSelection: () => ({ mode: "local" }),
    setSubmitting: vi.fn(),
    buildFleetThreadStart: mocks.buildFleetThreadStart,
  }),
}));

beforeEach(() => {
  nextCommandSeq = 0;
  vi.clearAllMocks();
});

it("uploads draft attachments to the paired transport host, starts the fleet thread, and omits forwarded upload refs from local cleanup (#6592)", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const eagerDraftAttachments = [
    {
      ...mocks.draft.attachments[0]!,
      uploadEnvironmentId: "studio",
      uploadedAttachmentId: "att_uploaded_1",
    },
  ];
  const originalAttachments = mocks.draft.attachments;
  mocks.draft.attachments = eagerDraftAttachments;
  const uploaded = [{ type: "image", id: "att_uploaded_1", name: "shot.png", mimeType: "image/png", sizeBytes: 128 }];
  mocks.prepareFleetStartAttachments.mockResolvedValueOnce(uploaded);
  mocks.buildFleetThreadStart.mockImplementationOnce((_meta, atts) => ({
    transportEnvironmentId: "studio",
    machineLabel: "Cloud",
    threadId: "goat2-remote:cloud:draft",
    input: { message: { messageId: "msg-1", attachments: atts } },
  }));
  mocks.start.mockResolvedValueOnce(AsyncResult.success({ threadId: "goat2-remote:cloud:t-1" }));

  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(() => root.render(<NewTaskDraftScreen primaryHost={EnvironmentId.make("studio")} />));
    await act(async () => container.querySelector("button")!.click());
    expect(mocks.alert).not.toHaveBeenCalled();
    expect(mocks.prepareFleetStartAttachments).toHaveBeenCalledWith(
      expect.objectContaining({
        environmentId: "studio",
        draftKey: "draft",
        attachments: eagerDraftAttachments,
      }),
    );
    expect(mocks.buildFleetThreadStart).toHaveBeenCalledWith(expect.anything(), uploaded, mocks.draft);
    expect(mocks.start).toHaveBeenCalledWith({
      environmentId: "studio",
      input: { message: { messageId: "msg-1", attachments: uploaded } },
    });
    expect(mocks.clearDraft).toHaveBeenCalledWith("draft", expect.anything());
    // Mobile hands the full draft snapshot (including eager upload ids) to cleanup, which now
    // deletes the pending draft uploads on the paired host via WS_METHODS.attachmentsDelete (#6592).
    expect(mocks.cleanupUnused).toHaveBeenCalledWith(eagerDraftAttachments);
  } finally {
    mocks.draft.attachments = originalAttachments;
    await act(() => root.unmount());
  }
});

it("keeps the draft, rotates commandId on definite refusal, and preserves commandId on unknown_outcome", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  mocks.prepareFleetStartAttachments.mockRejectedValueOnce(new Error("Upload timed out"));
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(() => root.render(<NewTaskDraftScreen primaryHost={EnvironmentId.make("studio")} />));
    await act(async () => container.querySelector("button")!.click());
    expect(mocks.alert).toHaveBeenCalledWith("Could not start the thread on Cloud", "Upload timed out");
    expect(mocks.start).not.toHaveBeenCalled();
    expect(mocks.clearDraft).not.toHaveBeenCalled();

    // Definite refusal rotates commandId so editing and retrying does not idempotency_conflict.
    mocks.alert.mockClear();
    mocks.prepareFleetStartAttachments.mockResolvedValue([{ type: "image", id: "att_1" }]);
    mocks.buildFleetThreadStart.mockImplementation((meta) => ({
      transportEnvironmentId: "studio",
      machineLabel: "Cloud",
      threadId: "goat2-remote:cloud:draft",
      input: { message: { messageId: meta.messageId }, commandId: meta.commandId },
    }));
    mocks.start.mockResolvedValueOnce(
      AsyncResult.failure(Cause.fail(new Error("Update Cloud to start a thread with attachments."))),
    );
    await act(async () => container.querySelector("button")!.click());
    const firstCommandId = mocks.buildFleetThreadStart.mock.calls[0]?.[0]?.commandId;
    expect(mocks.alert).toHaveBeenCalledWith(
      "Could not start the thread on Cloud",
      "Update Cloud to start a thread with attachments.",
    );
    expect(mocks.clearDraft).not.toHaveBeenCalled();

    // Next attempt after definite refusal gets a rotated commandId; unknown_outcome keeps it.
    mocks.start.mockResolvedValueOnce(
      AsyncResult.failure(Cause.fail({ _tag: "Goat2ResultUnknownError", message: "Lost reply" })),
    );
    await act(async () => container.querySelector("button")!.click());
    const rotatedCommandId = mocks.buildFleetThreadStart.mock.calls[1]?.[0]?.commandId;
    expect(rotatedCommandId).not.toBe(firstCommandId);

    mocks.start.mockResolvedValueOnce(AsyncResult.success({ threadId: "goat2-remote:cloud:t-2" }));
    await act(async () => container.querySelector("button")!.click());
    const retryAfterUnknownId = mocks.buildFleetThreadStart.mock.calls[2]?.[0]?.commandId;
    expect(retryAfterUnknownId).toBe(rotatedCommandId);
  } finally {
    await act(() => root.unmount());
  }
});
