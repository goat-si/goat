import { EnvironmentId, ProjectId, type ModelSelection, type ServerConfig } from "@goat2/contracts";
import { describe, expect, it, vi } from "vite-plus/test";
import { remoteMachineKey } from "../../lib/fleetMachineKey";
import { composerDraftEnvironmentId } from "../../lib/composerAttachmentUploadQueue";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import type { ComposerDraft } from "../../state/use-composer-drafts";

vi.mock("react-native", () => ({ Platform: { OS: "ios" }, Alert: { alert: vi.fn() } }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "uuid-1" }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => ({}) } }));
vi.mock("../../state/entities", () => ({ useProjects: () => [] }));
vi.mock("../../state/projects", () => ({ projectEnvironment: {} }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (s: string) => s }));
vi.mock("./new-task-start-locations", () => ({ mergeNewTaskStartLocations: (a: unknown) => a, useNewTaskStartLocations: () => [] }));

import { buildNewTaskFleetThreadStart } from "./use-new-task-fleet";

const transportId = EnvironmentId.make("studio");
const fleetEnvId = remoteMachineKey(transportId, "mac-mini");
const modelSelection: ModelSelection = { instanceId: "codex" as never, model: "gpt-6.1-terra" };
const serverConfig = {
  environment: {
    capabilities: {
      attachmentUploads: true,
      fileAttachments: { maxUploadBytes: 50 * 1024 * 1024 },
    },
  },
  providers: [{ instanceId: "codex", enabled: true, models: [{ slug: "gpt-6.1-terra" }] }],
} as unknown as ServerConfig;

const target = {
  environmentId: fleetEnvId,
  transportEnvironmentId: transportId,
  machine: { nodeId: "mac-mini", name: "Mac Mini" },
  label: "Mac Mini",
  status: "online" as const,
};

const project = {
  environmentId: fleetEnvId,
  id: ProjectId.make("proj-1"),
  title: "GOAT",
  workspaceRoot: "/Users/dev/goat",
} as never;

const metadata = {
  threadId: "thr-draft-1",
  commandId: "cmd-1",
  messageId: "msg-1",
  createdAt: "2026-12-18T20:00:00Z",
} as never;

const imageDraft: DraftComposerAttachment = {
  id: "local-img-1",
  type: "image",
  name: "shot.png",
  mimeType: "image/png",
  sizeBytes: 128,
  fileUri: "file:///tmp/shot.png",
  previewUri: "file:///tmp/shot.png",
};

const fileDraft: DraftComposerAttachment = {
  id: "local-file-1",
  type: "file",
  name: "spec.txt",
  mimeType: "text/plain",
  sizeBytes: 64,
  fileUri: "file:///tmp/spec.txt",
};

const uploadedImage = {
  type: "image" as const,
  id: "att_remote_1" as never,
  name: "shot.png",
  mimeType: "image/png",
  sizeBytes: 128,
};

const uploadedFile = {
  type: "file" as const,
  id: "att_remote_2" as never,
  name: "spec.txt",
  mimeType: "text/plain",
  sizeBytes: 64,
};

function makeDraft(text: string, attachments: ReadonlyArray<DraftComposerAttachment>): ComposerDraft {
  return {
    text,
    attachments,
    modelSelection,
  } as unknown as ComposerDraft;
}

describe("mobile fleet remote start with attachments", () => {
  it("maps a fleet new-task draft to its paired transport host for eager attachment uploads", () => {
    const resolved = composerDraftEnvironmentId("new-task:draft-1", [transportId], [], {
      project: { environmentId: fleetEnvId },
    });
    expect(resolved).toBe(transportId);
  });

  it("builds a fleet thread start carrying uploaded image and file attachments with text", () => {
    const start = buildNewTaskFleetThreadStart({
      target,
      project,
      draft: makeDraft("Check these files", [imageDraft, fileDraft]),
      uploadedAttachments: [uploadedImage, uploadedFile],
      resolveWorkspace: () => ({ mode: "local", branch: null, worktreePath: null }),
      metadata,
      serverConfig,
      fallbackModel: modelSelection,
      defaultRuntimeMode: "full-access",
      startFromOrigin: false,
    });
    expect(start).not.toBeNull();
    expect(start?.transportEnvironmentId).toBe(transportId);
    expect(start?.input.message.text).toBe("Check these files");
    expect(start?.input.message.attachments).toEqual([uploadedImage, uploadedFile]);
  });

  it("supports attachments-only first turn (empty text) on a fleet machine", () => {
    const start = buildNewTaskFleetThreadStart({
      target,
      project,
      draft: makeDraft("   ", [imageDraft]),
      uploadedAttachments: [uploadedImage],
      resolveWorkspace: () => ({ mode: "local", branch: null, worktreePath: null }),
      metadata,
      serverConfig,
      fallbackModel: modelSelection,
      defaultRuntimeMode: "full-access",
      startFromOrigin: false,
    });
    expect(start).not.toBeNull();
    expect(start?.input.message.text).toBe("");
    expect(start?.input.message.attachments).toEqual([uploadedImage]);
  });

  it("refuses to build a fleet start that would silently drop all or some un-uploaded draft attachments", () => {
    const noneUploaded = buildNewTaskFleetThreadStart({
      target,
      project,
      draft: makeDraft("Has attachment", [imageDraft]),
      uploadedAttachments: [],
      resolveWorkspace: () => ({ mode: "local", branch: null, worktreePath: null }),
      metadata,
      serverConfig,
      fallbackModel: modelSelection,
      defaultRuntimeMode: "full-access",
      startFromOrigin: false,
    });
    expect(noneUploaded).toBeNull();

    const partialUploaded = buildNewTaskFleetThreadStart({
      target,
      project,
      draft: makeDraft("Has two attachments", [imageDraft, fileDraft]),
      uploadedAttachments: [uploadedImage],
      resolveWorkspace: () => ({ mode: "local", branch: null, worktreePath: null }),
      metadata,
      serverConfig,
      fallbackModel: modelSelection,
      defaultRuntimeMode: "full-access",
      startFromOrigin: false,
    });
    expect(partialUploaded).toBeNull();
  });
});
