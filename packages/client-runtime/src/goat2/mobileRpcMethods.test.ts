import {
  AuthFilesystemReadScope,
  AuthFilesystemWriteScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSettingsWriteScope,
  AuthStandardClientScopes,
  CommandId,
  EnvironmentId,
  GLOBAL_SKILLS_WS_METHODS,
  ProjectId,
  SecretProviderId,
  ThreadId,
  TurnItemId,
  WS_METHODS,
  sessionGrantsScope,
} from "@goat2/contracts";
import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { answerGoat2SecretRequest, openGoat2Handoff, respondGoat2Handoff } from "./handoffMethods.ts";
import {
  createGoat2AssetUrl,
  createGoat2AttachmentUploadUrl,
  resolveGoat2InlineToolOutputImage,
} from "./mediaMethods.ts";
import {
  discoverGoat2SourceControl,
  getGoat2PullRequestChecks,
  getGoat2PullRequestDetail,
  getGoat2PullRequestPreview,
  getGoat2PullRequestSummary,
  getGoat2ReviewDiffPreview,
  getGoat2ThreadPullRequest,
} from "./prMethods.ts";
import {
  createGoat2ProjectFromThread,
  createNewGoat2Project,
  mutateGoat2Project,
  writeGoat2WorkspaceFile,
} from "./projectMethods.ts";
import { makeGoat2RpcSession } from "./session.ts";
import {
  closeGoat2Terminal,
  openGoat2Terminal,
  subscribeGoat2TerminalMetadata,
} from "./terminalMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  recordGoat2AttachmentThread,
  recordGoat2OpenRequest,
  recordGoat2ProjectRoot,
  recordGoat2ThreadCardMeta,
} from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";
import { encodeRemoteMachineThreadId, rememberRemoteMachine } from "./remoteThreadIdentity.ts";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

const SAMPLE_PROJECT = {
  id: "proj-1",
  title: "Demo",
  workspaceRoot: "/repo",
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-12-01T00:00:00.000Z",
  updatedAt: "2026-12-01T00:00:00.000Z",
  deletedAt: null,
};

const SAMPLE_PR_SUMMARY = {
  host: "github.com",
  repository: "acme/app",
  number: 42,
  url: "https://github.com/acme/app/pull/42",
  state: "open" as const,
  title: "Add feature",
  headBranch: "feat/x",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-12-01T10:00:00.000Z",
  syncedAt: "2026-12-01T10:00:00.000Z",
  additions: 12,
  deletions: 3,
  changedFiles: 2,
};

const HANDOFF_CAPS = {
  sessions: {
    supportsMultipleProviderThreadsPerSession: false,
    supportsModelSwitchInSession: true,
    supportsProviderSwitchingViaHandoff: true,
    supportsRuntimeModeSwitchInSession: true,
    pendingRequestsSurviveRestart: true,
  },
  checkpointing: {
    appCanCheckpointFilesystem: true,
    supportsNestedCheckpointScopes: false,
    providerCanRollbackConversation: true,
    providerRollbackReturnsSnapshot: false,
    providerCanReadConversationSnapshot: false,
  },
} as unknown as ProviderCapabilities;

const PROVIDER_ENTRY: ServerProviderEntry = {
  instanceId: "codex",
  driver: "codex",
  enabled: true,
  capabilities: HANDOFF_CAPS,
  probe: {
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    models: [],
    checkedAt: "2026-12-01T00:00:00.000Z",
  },
};

function makePrepared(): PreparedConnection {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
}

describe("GOAT 2 mobile RPC methods", () => {
  it("wires media upload and asset URLs for attachments and workspace files", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "create_attachment_upload_url") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    attachmentUpload: {
                      attachmentId: "att-1",
                      relativeUrl: "/api/attachments/upload/tok-1",
                      expiresAt: 1_900_000_000_000,
                    },
                  },
                };
              }
              if (frame.type === "create_asset_url" || frame.type === "workspace_asset_url") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    assetUrl: {
                      relativeUrl: "/api/assets/tok-2/photo.png",
                      expiresAt: 1_900_000_000_000,
                    },
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          recordGoat2AttachmentThread(wire, "att-1", "t-1");
          recordGoat2ThreadCardMeta(wire, {
            threadId: "t-1",
            appliedSeq: 1,
            cwd: "/repo",
            projectId: "proj-1",
          });

          const upload = yield* createGoat2AttachmentUploadUrl(wire, {
            type: "image",
            name: "photo.png",
            mimeType: "image/png",
            sizeBytes: 1024,
          });
          const attAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "attachment", attachmentId: "att-1" },
          });
          const wsAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "workspace-file", threadId: ThreadId.make("t-1"), path: "img/photo.png" },
          });
          const draftAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "draft-workspace-file", cwd: "/repo", path: "img/draft.png" },
          });
          return { upload, attAsset, wsAsset, draftAsset, sent: host.sent };
        }),
      ),
    );

    expect(result.upload.attachmentId).toBe("att-1");
    expect(result.attAsset.relativeUrl).toBe("/api/assets/tok-2/photo.png");
    expect(result.wsAsset.sourcePath).toBe("img/photo.png");
    expect(result.draftAsset.sourcePath).toBe("img/draft.png");
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "create_attachment_upload_url" }),
        expect.objectContaining({ type: "create_asset_url", threadId: "t-1", attachmentId: "att-1" }),
        expect.objectContaining({
          type: "workspace_asset_url",
          cwd: "/repo",
          relativePath: "img/photo.png",
          threadId: "t-1",
        }),
        expect.objectContaining({ type: "workspace_asset_url", cwd: "/repo", relativePath: "img/draft.png" }),
      ]),
    );
  });

  it("wires attachments.delete to delete_attachment_upload and maps not_found cleanly (#6592)", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "delete_attachment_upload") {
                if (frame.attachmentId === "att-missing") {
                  return {
                    type: "command_result",
                    ok: false,
                    error: { code: "not_found", reason: "attachment_not_found", message: "attachment not found", retryable: false },
                  };
                }
                return { type: "command_result", ok: true, value: {} };
              }
              return undefined;
            },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket);
          yield* session.client[WS_METHODS.attachmentsDelete]({ attachmentId: "att-1" });
          const missing = yield* Effect.flip(
            session.client[WS_METHODS.attachmentsDelete]({ attachmentId: "att-missing" }),
          );
          return { missing, sent: host.sent };
        }),
      ),
    );

    expect(result.missing._tag).toBe("AssetAttachmentNotFoundError");
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "delete_attachment_upload", attachmentId: "att-1" }),
        expect.objectContaining({ type: "delete_attachment_upload", attachmentId: "att-missing" }),
      ]),
    );
  });

  it("mints tool-output-image asset URLs via get_turn_item + create_asset_url (Pen asset path)", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "get_turn_item") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    turnItem: {
                      id: "img-item-1",
                      threadId: "t-1",
                      runId: "r-1",
                      providerThreadId: null,
                      providerTurnId: null,
                      nativeItemRef: null,
                      parentItemId: null,
                      ordinal: 1,
                      status: "completed",
                      title: null,
                      startedAt: "2026-12-03T08:48:16.000Z",
                      completedAt: "2026-12-03T08:48:16.000Z",
                      updatedAt: "2026-12-03T08:48:16.000Z",
                      type: "dynamic_tool",
                      toolName: "view_image",
                      input: null,
                      output: [
                        { type: "image", mimeType: "image/png", attachmentId: "timg_mob_1" },
                      ],
                    },
                  },
                };
              }
              if (frame.type === "create_asset_url") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    assetUrl: {
                      relativeUrl: "/api/assets/tok-mob/timg_mob_1.png",
                      expiresAt: 1_900_000_000_000,
                    },
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const asset = yield* createGoat2AssetUrl(wire, {
            resource: {
              _tag: "tool-output-image",
              threadId: ThreadId.make("t-1"),
              itemId: TurnItemId.make("img-item-1"),
              index: 0,
            },
          });
          return { asset, sent: host.sent };
        }),
      ),
    );

    expect(result.asset.relativeUrl).toBe("/api/assets/tok-mob/timg_mob_1.png");
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "get_turn_item", threadId: "t-1", itemId: "img-item-1" }),
        expect.objectContaining({ type: "create_asset_url", threadId: "t-1", attachmentId: "timg_mob_1" }),
      ]),
    );
  });

  it("forwards machine via wireThread for remote-machine attachment, workspace-file, and tool-output-image assets", async () => {
    const remoteThreadId = ThreadId.make(encodeRemoteMachineThreadId("peer-1", "t-remote"));
    const remoteMachine = { nodeId: "peer-1", name: "Mac Studio" };
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "get_turn_item") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    turnItem: {
                      id: "img-remote-1",
                      threadId: "t-remote",
                      runId: "r-1",
                      providerThreadId: null,
                      providerTurnId: null,
                      nativeItemRef: null,
                      parentItemId: null,
                      ordinal: 1,
                      status: "completed",
                      title: null,
                      startedAt: "2026-12-03T08:48:16.000Z",
                      completedAt: "2026-12-03T08:48:16.000Z",
                      updatedAt: "2026-12-03T08:48:16.000Z",
                      type: "dynamic_tool",
                      toolName: "view_image",
                      input: null,
                      output: [{ type: "image", mimeType: "image/png", attachmentId: "timg_rem_1" }],
                    },
                  },
                };
              }
              if (frame.type === "create_asset_url" || frame.type === "workspace_asset_url") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    assetUrl: {
                      relativeUrl: `/api/assets/remote/${frame.type}.png`,
                      expiresAt: 1_900_000_000_000,
                    },
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          host.push({
            type: "host_status",
            subId: "sub-hs",
            remoteAssets: true,
            remoteThreadCommands: true,
          });

          rememberRemoteMachine(wire, remoteMachine);
          recordGoat2AttachmentThread(wire, "sc-remote.0", remoteThreadId);
          recordGoat2ThreadCardMeta(wire, {
            threadId: remoteThreadId,
            appliedSeq: 1,
            cwd: "/remote/repo",
            projectId: "proj-rem",
          });

          const attAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "attachment", attachmentId: "sc-remote.0" },
          });
          const wsAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "workspace-file", threadId: remoteThreadId, path: "shots/a.png" },
          });
          const toolAsset = yield* createGoat2AssetUrl(wire, {
            resource: {
              _tag: "tool-output-image",
              threadId: remoteThreadId,
              itemId: TurnItemId.make("img-remote-1"),
              index: 0,
            },
          });
          return { attAsset, wsAsset, toolAsset, sent: host.sent };
        }),
      ),
    );

    expect(result.attAsset.relativeUrl).toBe("/api/assets/remote/create_asset_url.png");
    expect(result.wsAsset.relativeUrl).toBe("/api/assets/remote/workspace_asset_url.png");
    expect(result.toolAsset.relativeUrl).toBe("/api/assets/remote/create_asset_url.png");
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          type: "create_asset_url",
          threadId: "t-remote",
          machine: remoteMachine,
          attachmentId: "sc-remote.0",
        }),
        expect.objectContaining({
          type: "workspace_asset_url",
          cwd: "/remote/repo",
          relativePath: "shots/a.png",
          threadId: "t-remote",
          machine: remoteMachine,
        }),
        expect.objectContaining({
          type: "get_turn_item",
          threadId: "t-remote",
          machine: remoteMachine,
          itemId: "img-remote-1",
        }),
        expect.objectContaining({
          type: "create_asset_url",
          threadId: "t-remote",
          machine: remoteMachine,
          attachmentId: "timg_rem_1",
        }),
      ]),
    );
  });

  it("relativizes workspace paths for media-file/workspace-file/draft-workspace-file, forwards offloaded media paths, rejects escapes, and preserves imageDimensions/fileRevision", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "workspace_asset_url" || frame.type === "create_asset_url") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    assetUrl: {
                      relativeUrl: "/api/assets/tok-meta/diagram.png",
                      expiresAt: 1_900_000_000_000,
                      imageDimensions: { width: 1280, height: 720 },
                      fileRevision: "rev-abc-123",
                    },
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          recordGoat2AttachmentThread(wire, "att-meta", "t-1");
          recordGoat2ThreadCardMeta(wire, {
            threadId: "t-1",
            appliedSeq: 1,
            cwd: "/repo",
            projectId: "proj-1",
          });

          const workspaceMedia = yield* createGoat2AssetUrl(wire, {
            resource: {
              _tag: "media-file",
              threadId: ThreadId.make("t-1"),
              path: "/repo/docs/diagram.png",
            },
          });
          const offloadedMedia = yield* createGoat2AssetUrl(wire, {
            resource: {
              _tag: "media-file",
              threadId: ThreadId.make("t-1"),
              path: "/Users/jun/.goat2/threads/t-1/blobs/shot.png",
            },
          });
          const draftInside = yield* createGoat2AssetUrl(wire, {
            resource: {
              _tag: "draft-workspace-file",
              cwd: "/repo",
              path: "/repo/assets/clip.mp4",
            },
          });
          const attMeta = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "attachment", attachmentId: "att-meta" },
          });
          const traversalError = yield* Effect.flip(
            createGoat2AssetUrl(wire, {
              resource: {
                _tag: "media-file",
                threadId: ThreadId.make("t-1"),
                path: "../etc/passwd",
              },
            }),
          );
          const draftOutsideError = yield* Effect.flip(
            createGoat2AssetUrl(wire, {
              resource: {
                _tag: "draft-workspace-file",
                cwd: "/repo",
                path: "/other/secret.png",
              },
            }),
          );
          const hostOnlyOutsideError = yield* Effect.flip(
            createGoat2AssetUrl(wire, {
              resource: {
                _tag: "media-file",
                threadId: ThreadId.make("t-1"),
                path: "/Users/jun/.goat2/threads/t-1/blobs/shot.png",
                hostOnly: true,
              },
            }),
          );
          const leadingBackslashError = yield* Effect.flip(
            createGoat2AssetUrl(wire, {
              resource: {
                _tag: "media-file",
                threadId: ThreadId.make("t-1"),
                path: "\\foo\\bar.png",
              },
            }),
          );
          return {
            workspaceMedia,
            offloadedMedia,
            draftInside,
            attMeta,
            traversalError,
            draftOutsideError,
            hostOnlyOutsideError,
            leadingBackslashError,
            sent: host.sent,
          };
        }),
      ),
    );

    expect(result.workspaceMedia).toMatchObject({
      relativeUrl: "/api/assets/tok-meta/diagram.png",
      sourcePath: "docs/diagram.png",
      imageDimensions: { width: 1280, height: 720 },
      fileRevision: "rev-abc-123",
    });
    expect(result.offloadedMedia).toMatchObject({
      sourcePath: "/Users/jun/.goat2/threads/t-1/blobs/shot.png",
      imageDimensions: { width: 1280, height: 720 },
      fileRevision: "rev-abc-123",
    });
    expect(result.draftInside.sourcePath).toBe("assets/clip.mp4");
    expect(result.attMeta).toMatchObject({
      imageDimensions: { width: 1280, height: 720 },
      fileRevision: "rev-abc-123",
    });
    expect(result.traversalError._tag).toBe("AssetWorkspacePathValidationError");
    expect(result.draftOutsideError._tag).toBe("AssetWorkspacePathValidationError");
    expect(result.hostOnlyOutsideError._tag).toBe("AssetWorkspacePathValidationError");
    expect(result.leadingBackslashError._tag).toBe("AssetWorkspacePathValidationError");
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          type: "workspace_asset_url",
          cwd: "/repo",
          relativePath: "docs/diagram.png",
          threadId: "t-1",
        }),
        expect.objectContaining({
          type: "workspace_asset_url",
          cwd: "/repo",
          relativePath: "/Users/jun/.goat2/threads/t-1/blobs/shot.png",
          threadId: "t-1",
        }),
        expect.objectContaining({
          type: "workspace_asset_url",
          cwd: "/repo",
          relativePath: "assets/clip.mp4",
        }),
      ]),
    );
  });

  it("resolves older inline-only tool-output images as data URLs without re-fetching after createGoat2AssetUrl and reports omitted images unavailable", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          let getTurnItemCalls = 0;
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "get_turn_item") {
                getTurnItemCalls += 1;
                if (frame.itemId === "inline-item-1") {
                  return {
                    type: "command_result",
                    ok: true,
                    value: {
                      turnItem: {
                        id: "inline-item-1",
                        threadId: "t-1",
                        runId: "r-1",
                        providerThreadId: null,
                        providerTurnId: null,
                        nativeItemRef: null,
                        parentItemId: null,
                        ordinal: 1,
                        status: "completed",
                        title: null,
                        startedAt: "2026-12-03T08:48:16.000Z",
                        completedAt: "2026-12-03T08:48:16.000Z",
                        updatedAt: "2026-12-03T08:48:16.000Z",
                        type: "dynamic_tool",
                        toolName: "view_image",
                        input: null,
                        output: [
                          { type: "image", mimeType: "image/png", data: "AAAA" },
                          { type: "image", mimeType: "image/png" },
                        ],
                      },
                    },
                  };
                }
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    turnItem: {
                      id: "omitted-item-1",
                      threadId: "t-1",
                      runId: "r-1",
                      providerThreadId: null,
                      providerTurnId: null,
                      nativeItemRef: null,
                      parentItemId: null,
                      ordinal: 2,
                      status: "completed",
                      title: null,
                      startedAt: "2026-12-03T08:48:16.000Z",
                      completedAt: "2026-12-03T08:48:16.000Z",
                      updatedAt: "2026-12-03T08:48:16.000Z",
                      type: "dynamic_tool",
                      toolName: "view_image",
                      input: null,
                      output: null,
                      outputOmitted: true,
                    },
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const assetError = yield* Effect.flip(
            createGoat2AssetUrl(wire, {
              resource: {
                _tag: "tool-output-image",
                threadId: ThreadId.make("t-1"),
                itemId: TurnItemId.make("inline-item-1"),
                index: 0,
              },
            }),
          );
          const inline = yield* resolveGoat2InlineToolOutputImage(wire, {
            threadId: "t-1",
            itemId: "inline-item-1",
            index: 0,
          });
          const stripped = yield* resolveGoat2InlineToolOutputImage(wire, {
            threadId: "t-1",
            itemId: "inline-item-1",
            index: 1,
          });
          const omitted = yield* resolveGoat2InlineToolOutputImage(wire, {
            threadId: "t-1",
            itemId: "omitted-item-1",
            index: 0,
          });
          return { assetError, inline, stripped, omitted, getTurnItemCalls };
        }),
      ),
    );

    expect(result.assetError._tag).toBe("AssetWorkspaceAssetNotFoundError");
    expect(result.inline).toEqual({
      status: "inline",
      dataUrl: "data:image/png;base64,AAAA",
      mimeType: "image/png",
    });
    expect(result.stripped).toEqual({ status: "unavailable" });
    expect(result.omitted).toEqual({ status: "unavailable" });
    // 1 call for inline-item-1 (cached for both index 0 & 1) + 1 call for omitted-item-1
    expect(result.getTurnItemCalls).toBe(2);

    // Transient transport errors return "error" (preserving retry) instead of "unavailable".
    const transient = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "get_turn_item") {
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "internal",
                    reason: "transient_timeout",
                    message: "Temporary timeout",
                    retryable: true,
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          return yield* resolveGoat2InlineToolOutputImage(wire, {
            threadId: "t-1",
            itemId: "transient-item-1",
            index: 0,
          });
        }),
      ),
    );
    expect(transient).toEqual({ status: "error" });
  });

  it("opens a remote thread's file through the paired host only when it serves files of other machines", async () => {
    const mint = (forwarding: boolean) => run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { assetUrl: { relativeUrl: "/api/assets/tok/shot.png", expiresAt: 1 } } }) });
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      if (forwarding) host.push({ type: "host_status", subId: "sub-hs", remoteAssets: true });
      const result = yield* Effect.result(wire.command({
        type: "create_asset_url",
        threadId: ThreadId.make(encodeRemoteMachineThreadId("peer-1", "t-2")),
        attachmentId: "att-9",
      }));
      return { result, sent: host.sent };
    })));
    const older = await mint(false);
    expect(older.result._tag).toBe("Failure");
    expect(older.sent.some((f) => f.type === "create_asset_url")).toBe(false);
    const forwarded = await mint(true);
    expect(forwarded.result._tag).toBe("Success");
    expect(forwarded.sent.filter((f) => f.type === "create_asset_url")).toEqual([
      expect.objectContaining({ threadId: "t-2", machine: expect.objectContaining({ nodeId: "peer-1" }), attachmentId: "att-9" }),
    ]);
  });


  it("answers a remote thread's secret request on its machine only when the paired host carries secret answers there", async () => {
    const hello = { type: "phone_hello", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: ["secret_requests"], hostVersion: "test" },
      environmentId: "machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz" };
    const answer = (forwarding: boolean) => run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ hello, command: () => ({ type: "command_result", ok: true }) });
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      if (forwarding) host.push({ type: "host_status", subId: "sub-hs", remoteSecretAnswers: true });
      const result = yield* Effect.result(answerGoat2SecretRequest(wire, {
        threadId: ThreadId.make(encodeRemoteMachineThreadId("peer-1", "t-2")),
        turnItemId: TurnItemId.make("sec-remote"),
        answer: { type: "save", secret: "CANARY-REMOTE" },
      }));
      return { result, sent: host.sent };
    })));
    const older = await answer(false);
    expect(older.result._tag).toBe("Failure");
    expect(older.sent.some((f) => f.type === "answer_secret_request")).toBe(false);
    const forwarded = await answer(true);
    expect(forwarded.result._tag).toBe("Success");
    expect(forwarded.sent.filter((f) => f.type === "answer_secret_request")).toEqual([
      expect.objectContaining({ threadId: "t-2", machine: expect.objectContaining({ nodeId: "peer-1" }), requestId: "sec-remote" }),
    ]);
  });

  it("refuses secret answers locally without transmitting when host does not advertise secret_requests, and sends them when advertised", async () => {
    const blocked = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: () => ({ type: "command_result", ok: true }),
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const error = yield* Effect.flip(
            answerGoat2SecretRequest(wire, {
              threadId: ThreadId.make("t-1"),
              turnItemId: TurnItemId.make("sec-blocked"),
              answer: { type: "save", secret: "super-secret-value" },
            }),
          );
          return { error, sent: host.sent };
        }),
      ),
    );
    expect(blocked.error.reason).toBe("load_failed");
    expect(blocked.sent).toHaveLength(0);

    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            hello: {
              type: "phone_hello",
              hello: {
                protocolVersion: 1,
                minProtocolVersion: 1,
                capabilities: ["secret_requests"],
                hostVersion: "test",
              },
              environmentId: "machine",
              label: "Machine",
              phoneId: "abcdefghijklmnopqrstuvwxyz",
            },
            command: () => ({ type: "command_result", ok: true }),
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          recordGoat2OpenRequest(wire, "t-1", {
            requestId: "ho-1",
            runId: "run-1",
            itemId: null,
            kind: "handoff",
            summary: "Complete login",
            handoff: {
              target: { kind: "desktop", controlId: "ctrl-1" },
              title: "Complete sign-in on desktop",
              location: "The desktop session",
            },
          });

          yield* answerGoat2SecretRequest(wire, {
            threadId: ThreadId.make("t-1"),
            turnItemId: TurnItemId.make("sec-1"),
            answer: {
              type: "reference",
              reference: {
                provider: SecretProviderId.make("onepassword"),
                reference: "op://Vault/API/token",
              },
            },
          });
          const opened = yield* openGoat2Handoff(wire, {
            threadId: ThreadId.make("t-1"),
            handoffId: TurnItemId.make("ho-1"),
          });
          const completed = yield* respondGoat2Handoff(wire, {
            threadId: ThreadId.make("t-1"),
            handoffId: TurnItemId.make("ho-1"),
            action: "completed",
          });
          return { opened, completed, sent: host.sent };
        }),
      ),
    );

    expect(result.opened.handoff.state).toBe("opened");
    expect(result.opened.human?.location).toBe("The desktop session");
    expect(result.completed.state).toBe("completed");
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          type: "answer_secret_request",
          threadId: "t-1",
          requestId: "sec-1",
          answer: { type: "reference", reference: { provider: "onepassword", reference: "op://Vault/API/token" } },
        }),
        expect.objectContaining({ type: "handoff_take_over", threadId: "t-1", requestId: "ho-1" }),
        expect.objectContaining({ type: "resolve_request", threadId: "t-1", requestId: "ho-1", outcome: "accept" }),
      ]),
    );
  });

  it("wires pull requests, source control discovery, and review diff preview", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "pull_request_get") {
                return {
                  type: "command_result",
                  ok: true,
                  value: frame.includeDetail
                    ? {
                        pullRequestDetail: {
                          summary: SAMPLE_PR_SUMMARY,
                          body: "PR body",
                          checks: [{ name: "CI", status: "success", description: null, url: null }],
                          mergeCapabilities: { merge: true, squash: true, rebase: false },
                        },
                      }
                    : { pullRequest: SAMPLE_PR_SUMMARY },
                };
              }
              if (frame.type === "thread_pull_request") {
                return {
                  type: "command_result",
                  ok: true,
                  value: { threadPullRequest: { pullRequest: SAMPLE_PR_SUMMARY } },
                };
              }
              if (frame.type === "forge_providers") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    forgeProviders: [
                      {
                        kind: "github",
                        label: "GitHub CLI",
                        status: "available",
                        version: "2.60.0",
                        installHint: "brew install gh",
                        detail: null,
                        auth: { status: "authenticated", account: "octocat", host: "github.com", detail: null },
                      },
                    ],
                  },
                };
              }
              return undefined;
            },
            read: (frame) => {
              if (frame.type === "vcs_diff") {
                return {
                  type: "vcs_diff",
                  reqId: frame.reqId,
                  threadId: frame.threadId,
                  diff: {
                    scope: frame.scope,
                    state: "ready",
                    from: "sha-base",
                    to: "sha-head",
                    baseRef: "main",
                    headRef: "feat/x",
                    files: [{ path: "src/app.ts", previousPath: null, changeType: "change", additions: 5, deletions: 1 }],
                    totals: { count: 1, additions: 5, deletions: 1 },
                    turns: [],
                  },
                };
              }
              if (frame.type === "vcs_patch") {
                return {
                  type: "vcs_patch",
                  reqId: frame.reqId,
                  threadId: frame.threadId,
                  patch: { from: frame.from, to: frame.to, patch: "diff --git a/src/app.ts b/src/app.ts", truncated: false },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          host.push({ type: "host_status", subId: "status" });

          recordGoat2ProjectRoot(wire, "proj-1", "/repo");
          recordGoat2ThreadCardMeta(wire, { threadId: "t-1", appliedSeq: 1, cwd: "/repo", projectId: "proj-1" });

          const ref = { projectId: ProjectId.make("proj-1"), repository: "acme/app", number: 42 };
          const summary = yield* getGoat2PullRequestSummary(wire, ref);
          const detail = yield* getGoat2PullRequestDetail(wire, ref);
          const preview = yield* getGoat2PullRequestPreview(wire, ref);
          const checks = yield* getGoat2PullRequestChecks(wire, ref);
          const threadPr = yield* getGoat2ThreadPullRequest(wire, { threadId: "t-1" });
          const discovery = yield* discoverGoat2SourceControl(wire);
          const diffPreview = yield* getGoat2ReviewDiffPreview(wire, { cwd: "/repo", scope: "branch-range" });
          return { summary, detail, preview, checks, threadPr, discovery, diffPreview };
        }),
      ),
    );

    expect(result.summary.number).toBe(42);
    expect(result.detail.body).toBe("PR body");
    expect(result.preview.title).toBe("Add feature");
    expect(result.checks?.checks).toHaveLength(1);
    expect(result.threadPr?.pullRequest?.number).toBe(42);
    expect(result.discovery.sourceControlProviders[0]?.kind).toBe("github");
    expect(result.diffPreview.sources[0]?.diff).toContain("src/app.ts");
  });

  it("wires project mutations, createNew, createFromThread, writeFile, and terminal metadata stream", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "create_project") {
                return { type: "command_result", ok: true, value: { projectCreated: SAMPLE_PROJECT } };
              }
              if (frame.type === "update_project" || frame.type === "delete_project") {
                return { type: "command_result", ok: true, value: { project: SAMPLE_PROJECT } };
              }
              if (frame.type === "open_project_folder") {
                return { type: "command_result", ok: true, value: { projectOpened: { project: SAMPLE_PROJECT, created: false } } };
              }
              if (frame.type === "workspace_write_file") {
                return { type: "command_result", ok: true, value: { workspaceFileWritten: { relativePath: frame.relativePath, version: "v2" } } };
              }
              if (frame.type === "terminal_list") {
                return { type: "command_result", ok: true, value: { terminals: [] } };
              }
              if (frame.type === "terminal_open") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    terminal: {
                      terminalId: "host-term-1",
                      threadId: frame.threadId,
                      title: "zsh",
                      cwd: frame.cwd ?? "/repo",
                      cols: frame.cols,
                      rows: frame.rows,
                      argv: ["zsh"],
                      live: true,
                    },
                  },
                };
              }
              if (frame.type === "terminal_close") {
                return { type: "command_result", ok: true };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          recordGoat2ThreadCardMeta(wire, { threadId: "t-1", appliedSeq: 1, cwd: "/repo", projectId: "proj-1" });
          const created = yield* mutateGoat2Project(wire, {
            type: "project.create",
            commandId: CommandId.make("c-p1"),
            projectId: ProjectId.make("proj-1"),
            title: "Demo",
            workspaceRoot: "/repo",
          });
          const createdNew = yield* createNewGoat2Project(wire, { name: "Demo" });
          const fromThread = yield* createGoat2ProjectFromThread(wire, { threadId: ThreadId.make("t-1") });
          const written = yield* writeGoat2WorkspaceFile(wire, {
            threadId: ThreadId.make("t-1"),
            cwd: "/repo",
            relativePath: "README.md",
            contents: "# Hello\n",
          });
          yield* writeGoat2WorkspaceFile(wire, {
            threadId: ThreadId.make(encodeRemoteMachineThreadId("remote-1", "t-2")),
            cwd: "/repo",
            relativePath: "remote.md",
            contents: "remote",
          });

          const ready = yield* Deferred.make<void>();
          const metaFiber = yield* Effect.forkChild(
            subscribeGoat2TerminalMetadata(wire).pipe(
              Stream.tap(() => Deferred.succeed(ready, undefined).pipe(Effect.ignore)),
              Stream.take(3),
              Stream.runCollect,
            ),
          );
          yield* Deferred.await(ready);
          yield* openGoat2Terminal(wire, { threadId: "t-1", terminalId: "term-1", cwd: "/repo", cols: 80, rows: 24 });
          yield* closeGoat2Terminal(wire, { threadId: "t-1", terminalId: "term-1" });
          const metaEvents = yield* Fiber.join(metaFiber);
          return { created, createdNew, fromThread, written, metaEvents, sent: host.sent };
        }),
      ),
    );

    expect(result.created.id).toBe("proj-1");
    expect(result.createdNew.projectId).toBe("proj-1");
    expect(result.fromThread.projectId).toBe("proj-1");
    expect(result.written).toEqual({ relativePath: "README.md", version: "v2" });
    expect(result.sent).toEqual(expect.arrayContaining([
      expect.objectContaining({ type: "workspace_write_file", threadId: "t-1", relativePath: "README.md" }),
      expect.objectContaining({ type: "workspace_write_file", threadId: "t-2", machine: { nodeId: "remote-1", name: "remote-1" }, relativePath: "remote.md" }),
    ]));
    expect(result.metaEvents.map((e) => e.type)).toEqual(["snapshot", "upsert", "remove"]);
  });

  it("exposes goatBot* capabilities, serverGetConfig, and providerHandoff from providers frame", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            subscriptions: {
              subscribe_providers: [
                {
                  type: "providers",
                  providers: [PROVIDER_ENTRY],
                  providerHandoff: true,
                },
              ],
            },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: true,
          });
          yield* session.ready;
          const events = yield* session.subscribeServerConfig().pipe(Stream.take(2), Stream.runCollect);
          const config = yield* session.client[WS_METHODS.serverGetConfig]({});
          return { events, config };
        }),
      ),
    );

    expect(result.config.environment.capabilities).toMatchObject({
      goatBotMemberModelEdit: true,
      goatBotProfiles: true,
      goatBotProfileEdit: true,
      goatBotMembers: true,
      goatBotNotes: true,
      goatBotInstructions: true,
      goatBotStatus: true,
      goatBotTaskChanges: true,
      pullRequests: true,
      threadPinning: true,
      threadSnooze: true,
      threadSettlement: true,
    });
    // Attachment capabilities stay off until the host advertises them in phone_hello.capabilities.
    expect(result.config.environment.capabilities.attachmentUploads).toBeUndefined();
    expect(result.config.environment.capabilities.fileAttachments).toBeUndefined();
    expect(result.config.environment.capabilities.goatBotAttachments).toBeUndefined();
    const statusEvent = result.events.find((e) => e.type === "providerStatuses");
    expect(statusEvent?.type).toBe("providerStatuses");
    if (statusEvent?.type === "providerStatuses") {
      expect(statusEvent.payload.providers[0]?.continuation).toEqual({ groupKey: "goat2-handoff" });
      expect(statusEvent.payload.providers[0]?.supportsConversationRollback).toBe(true);
    }

    // When the host advertises "attachments" in phone_hello.capabilities, all three flags turn on.
    const withAttachments = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            hello: {
              type: "phone_hello",
              hello: {
                protocolVersion: 1,
                minProtocolVersion: 1,
                capabilities: ["attachments"],
                hostVersion: "test",
              },
              environmentId: "machine",
              label: "Machine",
              phoneId: "abcdefghijklmnopqrstuvwxyz",
            },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          return yield* session.client[WS_METHODS.serverGetConfig]({});
        }),
      ),
    );
    expect(withAttachments.environment.capabilities.attachmentUploads).toBe(true);
    expect(withAttachments.environment.capabilities.fileAttachments).toBeDefined();
    expect(withAttachments.environment.capabilities.goatBotAttachments).toBe(true);
  });

  it("exposes composer capabilities, live settings updates, CUA/skills reads, and clamped PR list/filter RPCs", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            // #6330: a host that keeps model picker stars says so in phone_hello.
            hello: {
              type: "phone_hello",
              hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: ["model_favorites"], hostVersion: "test" },
              environmentId: "machine",
              label: "Machine",
              phoneId: "abcdefghijklmnopqrstuvwxyz",
            },
            command: (frame) => {
              if (frame.type === "create_project") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    projectCreated: {
                      ...SAMPLE_PROJECT,
                      id: "proj-1",
                      title: "App",
                      workspaceRoot: "/repo/app",
                    },
                  },
                };
              }
              if (frame.type === "computer_use_permissions") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    computerUsePermissions: {
                      platform: "macos",
                      state: "ready",
                      accessibility: "granted",
                      screenRecording: "granted",
                      nextStep: null,
                      panes: {
                        accessibility: {
                          url: "x-apple.systempreferences:accessibility",
                          name: "Accessibility",
                        },
                        screenRecording: {
                          url: "x-apple.systempreferences:screen",
                          name: "Screen Recording",
                        },
                      },
                      checkedAt: 1_700_000_000_000,
                      enabled: true,
                    },
                  },
                };
              }
              if (frame.type === "list_desktop_apps") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    desktopApps: {
                      platform: "macos",
                      computerUseEnabled: true,
                      windowTitlesAvailable: true,
                      apps: [
                        {
                          id: "com.apple.Safari",
                          name: "Safari",
                          running: true,
                          frontmost: true,
                          installed: true,
                          alwaysAllowed: false,
                        },
                      ],
                    },
                  },
                };
              }
              if (frame.type === "rescan_global_skills") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    globalSkills: {
                      globalSkillsDir: "/Users/jun/.goat/skills",
                      skills: [
                        {
                          name: "goat:deploy",
                          displayName: "Deploy",
                          description: "Deploy workflow",
                          path: "/Users/jun/.goat/skills/deploy/SKILL.md",
                          scope: "goat",
                          enabled: true,
                        },
                      ],
                    },
                  },
                };
              }
              if (frame.type === "pull_request_list") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    pullRequestList: {
                      scopeId: "scope-1",
                      host: "github.com",
                      repository: "acme/app",
                      items: [
                        {
                          host: "github.com",
                          repository: "acme/app",
                          number: 42,
                          url: "https://github.com/acme/app/pull/42",
                          state: "open",
                          title: "Fix mobile composer",
                          headBranch: "feat/composer",
                          baseBranch: "main",
                          isDraft: false,
                          updatedAt: "2026-12-03T12:00:00Z",
                          syncedAt: "2026-12-03T12:00:00Z",
                          author: { login: "alice", name: "Alice", avatarUrl: null },
                        },
                      ],
                      truncated: false,
                      continues: false,
                    },
                  },
                };
              }
              return { type: "command_result", ok: true };
            },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: true,
          });
          yield* session.ready;

          // Populate project root in threadRegistry via public project mutation RPC.
          yield* session.client[WS_METHODS.projectsMutate]({
            type: "project.create",
            commandId: CommandId.make("cid-open-proj"),
            projectId: ProjectId.make("proj-1"),
            title: "App",
            workspaceRoot: "/repo/app",
          });

          // Subscribe server config and push a live HostFrame::Settings turning computerUseEnabled off.
          const configEventsFiber = yield* session.subscribeServerConfig().pipe(
            Stream.take(2),
            Stream.runCollect,
            Effect.forkChild,
          );
          for (let i = 0; i < 50 && !host.sent.some((f) => f.type === "subscribe_settings"); i++) {
            yield* Effect.yieldNow;
          }
          const settingsSub = host.sent.find((f) => f.type === "subscribe_settings");
          if (!settingsSub || settingsSub.type !== "subscribe_settings") {
            return yield* Effect.fail(new Error("Expected subscribe_settings frame on session connect"));
          }
          const initialConfig = yield* session.client[WS_METHODS.serverGetConfig]({});
          host.push({
            type: "settings",
            subId: settingsSub.subId,
            settings: {
              goatBotAlerts: "needs_you",
              newWorktreesStartFromOrigin: true,
              textGenerationModelSelection: { instanceId: "codex", model: "gpt-6-luna" },
              threadTitleInstructions: "",
              disabledGlobalSkills: ["goat:old"],
              defaultExecutionMachine: "desk",
              agentToolListing: "core",
              enableAgentThemeWrites: false,
              disabledBuiltInSkills: ["goat-docs"],
              mcpServers: {},
              storageCleanup: {
                keepSnapshotsDays: 14,
                keepWorktreesDays: 14,
                keepCompletedRunsDays: 30,
              },
              snoozePresets: [],
              snoozeLimitedThreads: false,
              autoResumeLimitedThreads: false,
              sidebarAutoSettleOnMerge: true,
              sidebarAutoSettleKeepPullRequests: false,
              keepAwakeWhileAgentsWork: true,
              computerUseEnabled: false,
              cuaStrictInputGuards: true,
              enableAgentBrowserAccess: false,
              blockedBrowserHosts: ["example.com"],
              modelFavorites: [
                { provider: "codex", model: "gpt-6-luna" },
                { provider: "Not a slug", model: "dropped" },
              ],
            },
          });
          const configEvents = Array.from(yield* Fiber.join(configEventsFiber));
          const updatedConfig = yield* session.client[WS_METHODS.serverGetConfig]({});

          const cuaStatus = yield* session.client[WS_METHODS.serverCheckComputerUse]({});
          const cuaApps = yield* session.client[WS_METHODS.computerUseApps]({});
          const globalSkills = yield* session.client[GLOBAL_SKILLS_WS_METHODS.globalRescan]({});
          const prList = yield* session.client[WS_METHODS.pullRequestsList]({
            state: "all",
            limit: 200,
          });
          const prFilters = yield* session.client[WS_METHODS.pullRequestsFilterOptions]({
            kind: "references",
            projectId: ProjectId.make("proj-1"),
          });

          return {
            initialConfig,
            updatedConfig,
            configEvents,
            cuaStatus,
            cuaApps,
            globalSkills,
            prList,
            prFilters,
            sent: host.sent,
          };
        }),
      ),
    );

    expect(result.initialConfig.environment.capabilities.builtInSkills).toEqual([
      "goat-discipline",
      "goat-docs",
    ]);
    expect(result.initialConfig.environment.capabilities.devDisciplineSkill).toBe(true);
    expect(result.initialConfig.environment.capabilities.inlineMessageContext).toBe(true);
    expect(result.initialConfig.settings.enableCua).toBe(true);
    // Part 6A-4/6B-1: GOAT 2 host defaults (strict input guards are opt-in, off by default).
    expect(result.initialConfig.settings.cuaStrictInputGuards).toBe(false);
    expect(result.initialConfig.settings.enableAgentBrowserAccess).toBe(true);
    // Track 6A-2: GOAT 2 hosts enforce blocked hosts, so the capability is no longer denied.
    expect(result.initialConfig.environment.capabilities.blockedBrowserHosts).toBeUndefined();
    expect(result.initialConfig.settings.blockedBrowserHosts).toEqual([]);

    expect(result.configEvents.map((e) => e.type)).toEqual(["snapshot", "settingsUpdated"]);
    expect(result.updatedConfig.settings.enableCua).toBe(false);
    expect(result.updatedConfig.settings.cuaStrictInputGuards).toBe(true);
    expect(result.updatedConfig.settings.enableAgentBrowserAccess).toBe(false);
    expect(result.updatedConfig.settings.blockedBrowserHosts).toEqual(["example.com"]);
    expect(result.updatedConfig.settings.disabledBuiltInSkills).toEqual(["goat-docs"]);
    expect(result.updatedConfig.settings.disabledGlobalSkills).toEqual(["goat:old"]);
    expect(result.updatedConfig.settings.defaultExecutionMachine).toBe("desk");
    // #6330: the host's stars become v1 favorites; before the feed answers they read as not kept (null),
    // and an entry v1 would refuse is left out instead of failing the whole settings decode.
    expect(result.initialConfig.settings.favorites).toBeNull();
    expect(result.updatedConfig.settings.favorites).toEqual([{ provider: "codex", model: "gpt-6-luna" }]);

    expect(result.cuaStatus).toMatchObject({
      platform: "darwin",
      running: true,
      tools: "available",
    });
    expect(result.cuaApps.apps).toEqual([{ id: "com.apple.Safari", name: "Safari" }]);
    expect(result.globalSkills).toEqual({
      globalSkillsDir: "/Users/jun/.goat/skills",
      skills: [
        expect.objectContaining({
          name: "goat:deploy",
          displayName: "Deploy",
          scope: "goat",
          enabled: true,
        }),
      ],
    });

    const prListFrame = result.sent.find((f) => f.type === "pull_request_list");
    expect(prListFrame).toMatchObject({
      type: "pull_request_list",
      cwd: "/repo/app",
      limit: 50,
    });
    expect(result.prList.entries).toHaveLength(1);
    expect(result.prList.entries[0]).toMatchObject({
      projectId: "proj-1",
      repository: "acme/app",
      number: 42,
      title: "Fix mobile composer",
    });
    expect(result.prFilters.references).toEqual([
      {
        reference: "#42",
        kind: "change-request",
        number: 42,
        title: "Fix mobile composer",
        state: "open",
      },
    ]);
    expect(result.prFilters.authors).toEqual([{ login: "alice", name: "Alice", avatarUrl: null }]);
  });

  it("derives sessionState from host-announced phone_hello scopes and falls back only for legacy hosts", async () => {
    const check = (hello: unknown) =>
      run(
        Effect.scoped(
          Effect.gen(function* () {
            const host = makeHostDouble({ hello });
            const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
              recordIdentity: false,
              subscribeProvidersOnConnect: false,
            });
            yield* session.ready;
            if (!session.sessionState) {
              return yield* Effect.fail(new Error("Expected session.sessionState on GOAT 2 Pen session"));
            }
            return yield* session.sessionState;
          }),
        ),
      );

    const baseHello = {
      type: "phone_hello",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
      environmentId: "machine",
      label: "Machine",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
    };

    const ownerState = await check({
      ...baseHello,
      trustLevel: "owner",
      scopes: [...AuthStandardClientScopes, "future:unknown-scope"],
    });
    expect(ownerState.authenticated).toBe(true);
    expect(sessionGrantsScope(ownerState, AuthSettingsWriteScope)).toBe(true);
    expect(sessionGrantsScope(ownerState, AuthFilesystemWriteScope)).toBe(true);
    expect(sessionGrantsScope(ownerState, AuthFilesystemReadScope)).toBe(true);
    // Scopes whose host frames are LocalUiOnly on paired phones are reconciled to false.
    expect(sessionGrantsScope(ownerState, "providers:manage")).toBe(false);
    expect(sessionGrantsScope(ownerState, "access:read")).toBe(false);
    expect(sessionGrantsScope(ownerState, "access:write")).toBe(false);
    expect(sessionGrantsScope(ownerState, "environment:maintain")).toBe(false);

    const narrowState = await check({
      ...baseHello,
      trustLevel: "owner",
      scopes: [AuthOrchestrationReadScope],
    });
    expect(sessionGrantsScope(narrowState, AuthOrchestrationReadScope)).toBe(true);
    expect(sessionGrantsScope(narrowState, AuthOrchestrationOperateScope)).toBe(false);
    expect(sessionGrantsScope(narrowState, AuthFilesystemReadScope)).toBe(false);

    const emptyState = await check({
      ...baseHello,
      trustLevel: "owner",
      scopes: [],
    });
    expect(sessionGrantsScope(emptyState, AuthOrchestrationReadScope)).toBe(false);

    const legacyState = await check(baseHello);
    expect(sessionGrantsScope(legacyState, AuthOrchestrationReadScope)).toBe(true);
    expect(sessionGrantsScope(legacyState, AuthFilesystemReadScope)).toBe(true);
    expect(sessionGrantsScope(legacyState, AuthSettingsWriteScope)).toBe(false);
  });

  it("preserves the owning host's reason for unavailable CUA reads on non-macOS instead of returning empty states", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "computer_use_permissions") {
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "unavailable",
                    reason: "not_available",
                    message: "computer use permissions are not available on this host",
                    retryable: false,
                  },
                };
              }
              if (frame.type === "list_desktop_apps") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    desktopApps: {
                      platform: "linux",
                      computerUseEnabled: false,
                      windowTitlesAvailable: false,
                      unavailableReason: "unsupported_platform",
                      apps: [],
                    },
                  },
                };
              }
              return { type: "command_result", ok: true };
            },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          const cuaStatus = yield* session.client[WS_METHODS.serverCheckComputerUse]({});
          const cuaAppsErr = yield* Effect.flip(session.client[WS_METHODS.computerUseApps]({}));
          return { cuaStatus, cuaAppsErr };
        }),
      ),
    );

    expect(result.cuaStatus).toMatchObject({
      platform: "other",
      running: false,
      tools: "unavailable",
      failure: "computer use permissions are not available on this host",
      display: {
        capability: "unavailable",
        reason: "computer use permissions are not available on this host",
      },
    });
    expect(String((result.cuaAppsErr as Error).message)).toBe(
      "Computer use isn't available on this host.",
    );

    const degradedWithApps = await run(
      Effect.scoped(
        Effect.gen(function* () {
          let call = 0;
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "list_desktop_apps") {
                call += 1;
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    desktopApps: {
                      platform: "macos",
                      computerUseEnabled: true,
                      windowTitlesAvailable: false,
                      unavailableReason: call === 1 ? "permissions_needed" : "helper_unavailable",
                      apps: [
                        {
                          id: "com.apple.Safari",
                          name: "Safari",
                          running: true,
                          frontmost: true,
                          installed: true,
                          alwaysAllowed: false,
                        },
                      ],
                    },
                  },
                };
              }
              return { type: "command_result", ok: true };
            },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          const permsErr = yield* Effect.flip(session.client[WS_METHODS.computerUseApps]({}));
          const helperErr = yield* Effect.flip(session.client[WS_METHODS.computerUseApps]({}));
          return { permsErr, helperErr };
        }),
      ),
    );
    expect(String((degradedWithApps.permsErr as Error).message)).toBe(
      "Computer use needs Accessibility and Screen Recording permission.",
    );
    expect(String((degradedWithApps.helperErr as Error).message)).toBe(
      "The computer use helper is not running.",
    );
  });

  it("surfaces computer_use_permissions diagnosticReason and does not swallow transport/auth CUA check failures", async () => {
    const diagResult = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) =>
              frame.type === "computer_use_permissions"
                ? {
                    type: "command_result",
                    ok: true,
                    value: {
                      computerUsePermissions: {
                        platform: "macos",
                        state: "driver_unavailable",
                        accessibility: "unknown",
                        screenRecording: "unknown",
                        nextStep: null,
                        diagnosticReason: "Helper binary is missing.",
                        panes: {
                          accessibility: {
                            url: "x-apple.systempreferences:accessibility",
                            name: "Accessibility",
                          },
                          screenRecording: {
                            url: "x-apple.systempreferences:screen",
                            name: "Screen Recording",
                          },
                        },
                        checkedAt: 1_700_000_000_000,
                        enabled: true,
                      },
                    },
                  }
                : { type: "command_result", ok: true },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          return yield* session.client[WS_METHODS.serverCheckComputerUse]({});
        }),
      ),
    );
    expect(diagResult).toMatchObject({
      platform: "darwin",
      running: false,
      tools: "unavailable",
      failure: "Helper binary is missing.",
      display: { capability: "unavailable", reason: "Helper binary is missing." },
    });

    const authErr = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) =>
              frame.type === "computer_use_permissions"
                ? {
                    type: "command_result",
                    ok: false,
                    error: {
                      code: "permission_denied",
                      reason: "not_authorized",
                      message: "Not authorized",
                      retryable: false,
                    },
                  }
                : { type: "command_result", ok: true },
          });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          return yield* Effect.flip(session.client[WS_METHODS.serverCheckComputerUse]({}));
        }),
      ),
    );
    expect(String((authErr as Error).message)).toContain("Not authorized");
  });
});
