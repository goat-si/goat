import "./useMobileGoatBotSession.testHarness";
import { act } from "react";
import { goatBotActivitySources } from "@goat2/client-runtime/goatBot";
import { BotProfile, EnvironmentId, ChannelQuestionId, ChannelTaskId } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { AsyncResult } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import {
  bot,
  detailAtom,
  environment,
  harness,
  registry,
  render,
  setupSession,
  unmountSession,
  view,
} from "./useMobileGoatBotSession.testHarness";
import { conversation, detail, typedAnswer } from "./useMobileGoatBotSession.fixtures";
import * as botSessions from "./useMobileGoatBotSession";
import { syncMobileGoatBotMembers } from "./mobileGoatBotMembers";
import { mobileGoatBotEnvironmentInput } from "./mobileGoatBotEnvironments";
import * as fileOwnership from "../../lib/composerAttachmentFiles";

beforeEach(setupSession);
afterEach(unmountSession);

describe("mobile GOAT Bot session selection", () => {
  it("does not wait for a late upload mint or delete it after environment removal", async () => {
    const env = EnvironmentId.make("removed-during-mint");
    const file = {
      id: "minting",
      type: "file" as const,
      name: "report.pdf",
      mimeType: "application/pdf",
      sizeBytes: 42,
      fileUri: "file:///documents/minting.pdf",
    };
    const started = Promise.withResolvers<void>();
    const mint = Promise.withResolvers<void>();
    const minted = Promise.withResolvers<void>();
    const deletes: unknown[] = [];
    harness.environments = [environment(env)];
    harness.items = [];
    harness.upload.mockReset().mockImplementation(async (input) => {
      started.resolve();
      await mint.promise;
      expect(input.onMinted("pending-late")).toBe("abandon");
      minted.resolve();
      return { status: "cancelled", attachmentId: "pending-late" };
    });
    harness.run.mockImplementation(async (_registry, _command, args) => {
      if ("input" in args && "attachmentId" in args.input) deletes.push(args.input.attachmentId);
      return { _tag: "Success", value: bot(env) };
    });
    await render();
    await act(async () => {
      view.session.onSend("hello", [file]);
      await started.promise;
    });
    await act(async () => {
      await botSessions.disposeMobileGoatBotEnvironment(env);
    });
    expect(harness.release).toHaveBeenCalledWith([file]);
    expect(fileOwnership.isComposerAttachmentFileRetained(file.fileUri)).toBe(false);
    await act(async () => {
      mint.resolve();
      await minted.promise;
    });
    expect(deletes).toEqual([]);
  });
  it("returns from removal immediately and releases the file after the aborted transfer settles", async () => {
    const env = EnvironmentId.make("remove-in-flight-upload");
    const uploadId = "pending-00000000-0000-4000-8000-000000000001-pdf";
    const file = {
      id: "in-flight",
      type: "file" as const,
      name: "report.pdf",
      mimeType: "application/pdf",
      sizeBytes: 42,
      fileUri: "file:///documents/in-flight.pdf",
    };
    harness.environments = [environment(env)];
    harness.items = [];
    const started = Promise.withResolvers<void>();
    const transfer = Promise.withResolvers<void>();
    const released = Promise.withResolvers<void>();
    harness.release.mockImplementation(async () => {
      released.resolve();
    });
    let signal: AbortSignal | undefined;
    harness.transfer.mockReset().mockImplementation(async (_uri, _url, options) => {
      signal = options.signal;
      started.resolve();
      await transfer.promise;
      throw new Error("transfer aborted");
    });
    harness.upload.mockReset().mockImplementation(async (input) => {
      expect(input.onMinted(uploadId)).toBe("continue");
      try {
        await input.transport("https://example.test/upload").done;
        return { status: "uploaded", attachmentId: uploadId };
      } catch (error) {
        return { status: "failed", step: "transfer", attachmentId: uploadId, error };
      }
    });
    const ingests: unknown[] = [];
    const deletes: unknown[] = [];
    harness.run.mockImplementation(async (_registry, _command, args) => {
      if ("input" in args && "attachmentId" in args.input) {
        deletes.push(args.input.attachmentId);
        return { _tag: "Success", value: undefined };
      }
      if ("input" in args && "idempotencyKey" in args.input) ingests.push(args.input);
      return { _tag: "Success", value: bot(env) };
    });
    await render();
    await act(async () => {
      expect(view.session.onSend("hello", [file])).toBe(true);
      await started.promise;
    });
    let settled = false;
    await act(async () => {
      void botSessions.disposeMobileGoatBotEnvironment(env).then(() => {
        settled = true;
      });
      await Promise.resolve();
    });
    try {
      expect(settled).toBe(true);
      expect(signal?.aborted).toBe(true);
      expect(fileOwnership.isComposerAttachmentFileRetained(file.fileUri)).toBe(true);
      expect(harness.release).not.toHaveBeenCalled();
    } finally {
      transfer.resolve();
    }
    await act(async () => {
      await released.promise;
    });
    expect(ingests).toEqual([]);
    expect(deletes).toEqual([]);
    expect(harness.release).toHaveBeenCalledWith([file]);
    expect(fileOwnership.isComposerAttachmentFileRetained(file.fileUri)).toBe(false);
  });
  it("returns from removal while a transfer and an earlier cleanup remain stalled", async () => {
    const env = EnvironmentId.make("stalled-removal");
    const file = {
      id: "held",
      type: "file" as const,
      name: "held.pdf",
      mimeType: "application/pdf",
      sizeBytes: 42,
      fileUri: "file:///documents/stalled.pdf",
    };
    const extra = {
      ...file,
      id: "extra",
      fileUri: "file:///documents/stalled-extra.pdf",
      uploadedAttachmentId: "pending-extra",
      uploadEnvironmentId: env,
    };
    const queued = {
      ...file,
      id: "queued",
      fileUri: "file:///documents/stalled-queued.pdf",
      uploadedAttachmentId: "pending-queued",
      uploadEnvironmentId: env,
    };
    const cleanupStarted = Promise.withResolvers<void>();
    const queuedCleanup = Promise.withResolvers<void>();
    const cleanup = Promise.withResolvers<void>();
    const started = Promise.withResolvers<void>();
    const transfer = Promise.withResolvers<never>();
    const failed = Promise.withResolvers<void>();
    const deletes: unknown[] = [];
    let signal: AbortSignal | undefined;
    harness.environments = [environment(env)];
    harness.items = [];
    harness.key
      .mockReturnValueOnce("old")
      .mockReturnValueOnce("held")
      .mockReturnValueOnce("queued");
    harness.release.mockImplementation(async (files) => {
      if (
        files.some(
          (file) =>
            typeof file === "object" && file !== null && "id" in file && file.id === "queued",
        )
      )
        queuedCleanup.resolve();
      cleanupStarted.resolve();
      await cleanup.promise;
    });
    harness.transfer.mockImplementation((_uri, _url, options) => {
      signal = options.signal;
      started.resolve();
      return transfer.promise;
    });
    harness.upload.mockImplementation(async (input) => {
      input.onMinted("pending-held");
      await input.transport("https://example.test/upload").done;
      return { status: "uploaded", attachmentId: "pending-held" };
    });
    harness.run.mockImplementation(async (_registry, _command, args) => {
      if ("input" in args && "attachmentId" in args.input) deletes.push(args.input.attachmentId);
      if ("input" in args && "idempotencyKey" in args.input) {
        failed.resolve();
        return { _tag: "Failure", cause: "offline" };
      }
      return { _tag: "Success", value: bot(env) };
    });
    await render();
    await act(async () => {
      view.session.onSend("first");
      await failed.promise;
    });
    await act(async () => {
      view.session.onDiscardInput("old");
      await cleanupStarted.promise;
    });
    await act(async () => {
      view.session.onSend("second", [file, extra]);
      await started.promise;
    });
    await act(async () => {
      expect(view.session.onSend("queued", [queued])).toBe(true);
    });
    expect(view.session.rows.some((row) => row.kind === "user" && row.text === "queued")).toBe(
      true,
    );
    let settled = false;
    await act(async () => {
      void botSessions.disposeMobileGoatBotEnvironment(env).then(() => {
        settled = true;
      });
      await queuedCleanup.promise;
    });
    expect(settled).toBe(true);
    expect(signal?.aborted).toBe(true);
    expect(fileOwnership.isComposerAttachmentFileRetained(file.fileUri)).toBe(true);
    expect(fileOwnership.isComposerAttachmentFileRetained(extra.fileUri)).toBe(false);
    expect(fileOwnership.isComposerAttachmentFileRetained(queued.fileUri)).toBe(false);
    expect(fileOwnership.isComposerAttachmentUploadRetained(env, "pending-extra")).toBe(false);
    expect(fileOwnership.isComposerAttachmentUploadRetained(env, "pending-queued")).toBe(false);
    expect(harness.release).toHaveBeenCalledWith([expect.objectContaining({ id: "extra" })]);
    expect(harness.release).toHaveBeenCalledWith([expect.objectContaining({ id: "queued" })]);
    expect(harness.release).not.toHaveBeenCalledWith([expect.objectContaining({ id: "held" })]);
    expect(deletes).toEqual([]);
  });
  it("repeated removals retain only the files still used by stalled transfers", async () => {
    const activeUris: string[] = [];
    const otherUris: string[] = [];
    for (const index of [1, 2]) {
      const env = EnvironmentId.make(`removed-repeated-${index}`);
      const file = {
        id: `active-${index}`,
        type: "file" as const,
        name: "held.pdf",
        mimeType: "application/pdf",
        sizeBytes: 42,
        fileUri: `file:///documents/repeated-active-${index}.pdf`,
      };
      const other = {
        ...file,
        id: `queued-${index}`,
        fileUri: `file:///documents/repeated-queued-${index}.pdf`,
      };
      const started = Promise.withResolvers<void>();
      const transfer = Promise.withResolvers<never>();
      harness.environments = [environment(env)];
      harness.items = [];
      harness.key.mockReturnValueOnce(`active-${index}`).mockReturnValueOnce(`queued-${index}`);
      harness.transfer.mockImplementation(() => {
        started.resolve();
        return transfer.promise;
      });
      harness.upload.mockImplementation(async (input) => {
        input.onMinted(`pending-${index}`);
        await input.transport("https://example.test/upload").done;
        return { status: "uploaded", attachmentId: `pending-${index}` };
      });
      await render();
      await act(async () => {
        view.session.onSend("active", [file]);
        await started.promise;
      });
      await act(async () => {
        view.session.onSend("queued", [other]);
      });
      await act(async () => {
        await botSessions.disposeMobileGoatBotEnvironment(env);
      });
      activeUris.push(file.fileUri);
      otherUris.push(other.fileUri);
      expect(activeUris.map(fileOwnership.isComposerAttachmentFileRetained)).toEqual(
        activeUris.map(() => true),
      );
      expect(otherUris.map(fileOwnership.isComposerAttachmentFileRetained)).toEqual(
        otherUris.map(() => false),
      );
    }
  });
  it("releases an earlier attachment while a later attachment is transferring", async () => {
    const env = EnvironmentId.make("later-transfer-removal");
    const first = {
      id: "first",
      type: "file" as const,
      name: "first.pdf",
      mimeType: "application/pdf",
      sizeBytes: 42,
      fileUri: "file:///documents/earlier.pdf",
    };
    const second = { ...first, id: "second", fileUri: "file:///documents/later.pdf" };
    const started = Promise.withResolvers<void>();
    const transfer = Promise.withResolvers<never>();
    const released = Promise.withResolvers<void>();
    let count = 0;
    harness.environments = [environment(env)];
    harness.items = [];
    harness.release.mockImplementation(async () => {
      released.resolve();
    });
    harness.transfer.mockImplementation(() =>
      ++count === 1 ? Promise.resolve({ status: 204 }) : (started.resolve(), transfer.promise),
    );
    harness.upload.mockImplementation(async (input) => {
      input.onMinted(`pending-${count}`);
      await input.transport("https://example.test/upload").done;
      return { status: "uploaded", attachmentId: `pending-${count}` };
    });
    await render();
    await act(async () => {
      view.session.onSend("two files", [first, second]);
      await started.promise;
    });
    await act(async () => {
      await botSessions.disposeMobileGoatBotEnvironment(env);
      await released.promise;
    });
    expect(fileOwnership.isComposerAttachmentFileRetained(first.fileUri)).toBe(false);
    expect(fileOwnership.isComposerAttachmentFileRetained(second.fileUri)).toBe(true);
    expect(harness.release).toHaveBeenCalledWith([first]);
  });
  it("keeps a shared upload available for another failed message after discard (#2388)", async () => {
    const env = EnvironmentId.make("shared-upload-regression");
    const uploadId = "pending-00000000-0000-4000-8000-000000000001-pdf";
    const file = {
      id: "local",
      type: "file" as const,
      name: "report.pdf",
      mimeType: "application/pdf",
      sizeBytes: 42,
      fileUri: "file:///documents/report.pdf",
      uploadedAttachmentId: uploadId,
      uploadEnvironmentId: env,
    };
    harness.environments = [environment(env)];
    harness.items = [];
    harness.key.mockReturnValueOnce("first").mockReturnValueOnce("second");
    let exists = true;
    const cleanup = Promise.withResolvers<void>();
    harness.release.mockImplementation(async () => {
      if (!fileOwnership.isComposerAttachmentUploadRetained(env, uploadId)) exists = false;
      cleanup.resolve();
    });
    harness.verify.mockImplementation(async () => ({ status: exists ? "verified" : "missing" }));
    harness.upload
      .mockReset()
      .mockResolvedValue({ status: "uploaded", attachmentId: "replacement" });
    const received: Array<{ idempotencyKey: string; attachments: unknown }> = [];
    const first = Promise.withResolvers<void>();
    const second = Promise.withResolvers<void>();
    const retried = Promise.withResolvers<void>();
    harness.run.mockImplementation(async (_registry, _command, args) => {
      if (!("input" in args) || !("idempotencyKey" in args.input))
        return { _tag: "Success", value: bot(env) };
      received.push(args.input);
      [first, second, retried][received.length - 1]?.resolve();
      return received.length < 3
        ? { _tag: "Failure", cause: "lost receipt" }
        : { _tag: "Success", value: { inputId: "accepted", state: "accepted" } };
    });
    await render();
    await act(async () => {
      view.session.onSend("first", [file]);
      await first.promise;
    });
    await act(async () => {
      view.session.onSend("second", [file]);
      await second.promise;
    });
    await act(async () => {
      view.session.onDiscardInput("first");
      await cleanup.promise;
    });
    expect(exists).toBe(true);
    await act(async () => {
      view.session.onRetryInput("second");
      await retried.promise;
    });
    expect(received[2]).toMatchObject({
      idempotencyKey: "second",
      attachments: [{ id: uploadId }],
    });
    expect(harness.upload).not.toHaveBeenCalled();
  });

  it("keeps failed uploads on disconnect and releases them when the environment is removed (#2388)", async () => {
    const env = EnvironmentId.make("removed-upload-regression");
    const file = {
      id: "local",
      type: "file" as const,
      name: "report.pdf",
      mimeType: "application/pdf",
      sizeBytes: 42,
      fileUri: "file:///documents/removed.pdf",
      uploadedAttachmentId: "pending-removed",
      uploadEnvironmentId: env,
    };
    harness.environments = [environment(env)];
    harness.items = [];
    harness.verify.mockReset().mockResolvedValue({ status: "verified" });
    const sent = Promise.withResolvers<void>();
    harness.run.mockImplementation(async (_registry, _command, args) => {
      if (!("input" in args) || !("idempotencyKey" in args.input))
        return { _tag: "Success", value: bot(env) };
      sent.resolve();
      return { _tag: "Failure", cause: "lost receipt" };
    });
    await render();
    await act(async () => {
      view.session.onSend("hello", [file]);
      await sent.promise;
    });
    harness.environments = [environment(env, false)];
    await render();
    expect(harness.release).not.toHaveBeenCalled();
    await act(async () => {
      await botSessions.disposeMobileGoatBotEnvironment(env);
    });
    expect(harness.release).toHaveBeenCalledWith([
      {
        id: file.id,
        type: file.type,
        name: file.name,
        mimeType: file.mimeType,
        sizeBytes: file.sizeBytes,
        fileUri: file.fileUri,
      },
    ]);
    expect(fileOwnership.isComposerAttachmentFileRetained(file.fileUri)).toBe(false);
  });
  it("retries an ambiguous send with the same uploaded references and client key (#2388)", async () => {
    const env = EnvironmentId.make("retry-attachments");
    const uploadedId = "pending-00000000-0000-4000-8000-000000000001-pdf";
    const file = {
      id: "local",
      type: "file" as const,
      name: "report.pdf",
      mimeType: "application/pdf",
      sizeBytes: 42,
      fileUri: "file:///documents/report.pdf",
    };
    harness.environments = [environment(env)];
    harness.items = [];
    harness.upload.mockReset().mockResolvedValue({ status: "uploaded", attachmentId: uploadedId });
    harness.verify.mockReset().mockResolvedValue({ status: "verified" });
    const ingests: Array<{ idempotencyKey: string; attachments: unknown }> = [];
    const firstAttempt = Promise.withResolvers<void>();
    const secondAttempt = Promise.withResolvers<void>();
    harness.run.mockImplementation(async (_registry, _command, args) => {
      if (!("input" in args) || !("idempotencyKey" in args.input))
        return { _tag: "Success", value: bot(env) };
      ingests.push(args.input);
      if (ingests.length === 1) firstAttempt.resolve();
      else secondAttempt.resolve();
      return ingests.length === 1
        ? { _tag: "Failure", cause: "lost receipt" }
        : { _tag: "Success", value: { inputId: "accepted", state: "accepted" } };
    });
    await render();
    await act(async () => {
      expect(view.session.onSend("hello", [file])).toBe(true);
      await firstAttempt.promise;
    });
    expect(
      view.session.rows.some((row) => row.kind === "user" && row.delivery.state === "failed"),
    ).toBe(true);
    await act(async () => {
      view.session.onRetryInput("request");
      await secondAttempt.promise;
    });
    expect(ingests).toHaveLength(2);
    expect(
      ingests.map(({ idempotencyKey, attachments }) => ({ idempotencyKey, attachments })),
    ).toEqual([
      {
        idempotencyKey: "request",
        attachments: [
          {
            type: "file",
            id: uploadedId,
            name: "report.pdf",
            mimeType: "application/pdf",
            sizeBytes: 42,
          },
        ],
      },
      {
        idempotencyKey: "request",
        attachments: [
          {
            type: "file",
            id: uploadedId,
            name: "report.pdf",
            mimeType: "application/pdf",
            sizeBytes: 42,
          },
        ],
      },
    ]);
    expect(harness.upload).toHaveBeenCalledTimes(1);
  });
  it("keeps a missing legacy stored bot offline without ensuring on another server", async () => {
    harness.botRef = bot(EnvironmentId.make("missing-A"));
    harness.environments = [environment("missing-B")];
    await render();
    expect(harness.run).not.toHaveBeenCalled();
    expect(harness.save).not.toHaveBeenCalled();
    expect(view.session.availability).toBe("offline");
    // Links in the history still shown resolve where that history lives.
    expect(view.session.historyEnvironmentId).toBe(EnvironmentId.make("missing-A"));
  });
  it("keeps a disconnected legacy stored bot offline without replacing its reference", async () => {
    harness.botRef = bot(EnvironmentId.make("offline-A"));
    harness.environments = [environment("offline-A", false), environment("offline-B")];
    await render();
    expect(harness.run).not.toHaveBeenCalled();
    expect(harness.save).not.toHaveBeenCalled();
    expect(view.session.availability).toBe("offline");
  });
  it("ensures on connected B when legacy A is offline and no bot is stored", async () => {
    harness.environments = [environment("new-A", false), environment("new-B")];
    await render();
    expect(harness.run).toHaveBeenCalledTimes(1);
    expect(harness.save).toHaveBeenCalledWith({ goatBotRef: bot(EnvironmentId.make("new-B")) });
    expect(view.session.availability).toBe("ready");
  });
  it("can send at once on a connected GOAT 2 host, which takes no Home claims", async () => {
    // The GOAT 2 session's config: the channel ledger and bot task threads, no goatBotHome.
    harness.environments = [
      mobileGoatBotEnvironmentInput({
        environmentId: EnvironmentId.make("goat2-mbp"),
        label: "jun's MacBook Pro",
        connection: { phase: "connected" },
        serverConfig: {
          environment: {
            label: "jun's MacBook Pro",
            capabilities: { repositoryIdentity: true, channelLedger: true, goatBotTaskThreads: true },
          },
          settings: {} as never,
        },
      }),
    ];
    await render();
    expect(harness.run).toHaveBeenCalledTimes(1);
    expect(harness.save).toHaveBeenCalledWith({ goatBotRef: bot(EnvironmentId.make("goat2-mbp")) });
    expect(view.session.availability).toBe("ready");
    expect(view.session.canSend).toBe(true);
  });
  it("does not ensure until delayed preferences identify stored B", async () => {
    harness.environments = [environment("loading-A"), environment("loading-B")];
    harness.loaded = false;
    await render();
    expect(harness.run).not.toHaveBeenCalled();
    harness.loaded = true;
    harness.botRef = bot(EnvironmentId.make("loading-B"));
    await render();
    expect(harness.run).toHaveBeenCalledTimes(1);
    expect(harness.save).toHaveBeenCalledWith({ goatBotRef: harness.botRef });
  });
  it("uses the shared claimed home B even when the stored bot belongs to A", async () => {
    const b = EnvironmentId.make("home-B");
    const claim = { environmentId: b, claimedAt: 1, claimId: "claim" };
    harness.botRef = bot(EnvironmentId.make("home-A"));
    harness.environments = [environment("home-A"), environment("home-B")].map((entry) => ({
      ...entry,
      homeTarget: {
        environmentId: entry.environmentId,
        connected: true,
        supportsHome: true,
        supportsBot: true,
        settingsLoaded: true,
        home: claim,
      },
    }));
    await render();
    expect(harness.run).toHaveBeenCalledTimes(1);
    expect(harness.save).toHaveBeenCalledWith({ goatBotRef: bot(b) });
    expect(view.session.availability).toBe("ready");
  });
});

describe("mobile GOAT Bot activity", () => {
  function setup(worker: object) {
    harness.environments = [environment("env")];
    harness.botRef = bot(EnvironmentId.make("env"));
    harness.items = conversation(worker);
    harness.workerShell = { activityRunStatus: "preparing", pendingRuntimeRequest: null };
    harness.shellReads.length = 0;
  }

  it("follows the acknowledged worker's shell, with when the work began and what it is", async () => {
    setup({ environmentId: "env", threadId: "worker-1" });
    await render();
    expect(view.session.activity).toEqual({ state: "working", text: "Copying files" });
    expect(harness.shellReads).toContain("worker-1");
    expect(registry.getNodes().has(detailAtom)).toBe(false);
  });

  it("follows a detail-only change while another screen keeps the worker loaded", async () => {
    setup({ environmentId: "env", threadId: "worker-1", runId: "run-1" });
    registry.set(detailAtom, detail("pending"));
    const unmountOtherScreen = registry.mount(detailAtom);
    try {
      await render();
      expect(view.session.activity?.text).toBe("Waiting for your approval");
      await act(async () => registry.set(detailAtom, detail("resolved")));
      expect(view.session.activity?.text).toBe("Copying files");
    } finally {
      unmountOtherScreen();
    }
  });

  it("never reads a remote worker through a local thread with the same id", async () => {
    setup({ environmentId: "env", threadId: "worker-1", host: "mac-studio" });
    registry.set(detailAtom, detail("pending"));
    const unmountOtherScreen = registry.mount(detailAtom);
    try {
      await render();
      expect(view.session.activity?.text).toBe("Copying files");
      expect(harness.shellReads).not.toContain("worker-1");
    } finally {
      unmountOtherScreen();
    }
  });
});

it("filters the task conversation and sends messages with its task id", async () => {
  const env = EnvironmentId.make("task-conversation");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  harness.supportsTaskThreads = true;
  view.taskId = ChannelTaskId.make("task-1");
  const sent = Promise.withResolvers<unknown>();
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") sent.resolve(args.input);
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  expect(view.session.rows.some((row) => row.kind === "bot" && row.text === "Checking now.")).toBe(
    true,
  );
  expect(
    view.session.rows.some((row) => row.kind === "user" && row.text === "Check the disks"),
  ).toBe(false);
  await act(async () => {
    expect(view.session.onSend("Follow up")).toBe(true);
  });
  expect(await sent.promise).toMatchObject({
    intent: "message",
    taskId: "task-1",
    text: "Follow up",
  });
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

const decodeProfile = Schema.decodeSync(BotProfile);
it("sends a member's message to the member's own conversation, and stops once it is deleted", async () => {
  const env = EnvironmentId.make("member-conversation");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  const profile = (state: "active" | "deleted") =>
    decodeProfile({
      botId: "research",
      role: "member",
      name: "Research",
      avatar: null,
      purpose: "",
      defaultModelSelection: null,
      defaultProjectId: null,
      environmentId: env,
      sessionThreadId: "thread-research",
      createdAt: "2026-11-07T00:00:00.000Z",
      updatedAt: "2026-11-07T00:00:00.000Z",
      state,
    });
  view.member = profile("active");
  const sent = Promise.withResolvers<{ conversationKey: string; replyAddress: object }>();
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.resolve(args.input);
      return { _tag: "Success", value: { inputId: "accepted", state: "accepted" } };
    }
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  expect(view.session.threadId).toBe("thread-research");
  await act(async () => {
    expect(view.session.onSend("find sources")).toBe(true);
  });
  expect(await sent.promise).toMatchObject({
    conversationKey: "thread-research",
    replyAddress: { kind: "goat", environmentId: env, threadId: "thread-research" },
    text: "find sources",
  });
  // The roster no longer lists the member (deleted on another device): nothing more is sent,
  // even from a screen still holding the old profile.
  harness.run.mockClear();
  syncMobileGoatBotMembers(env, []);
  await act(async () => {
    view.session.onSend("after delete");
  });
  expect(harness.run.mock.calls.filter(([, , args]) => args.input?.intent === "message")).toEqual(
    [],
  );
  view.member = profile("deleted");
  await render();
  expect(view.session.canSend).toBe(false);
  expect(view.session.onSend("still there?")).toBe(false);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("hands a member's chat its own conversation and session, so its activity line reads the member's steps", async () => {
  const env = EnvironmentId.make("member-steps");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.openAsks = true;
  const at = "2026-11-12T03:00:01.000Z";
  const worker = { environmentId: env, threadId: "goat-bot-session:scout", runId: "run-1" };
  const ledgerTask = {
    taskId: "turn-1",
    kind: "turn",
    taskVersion: 1,
    status: "completed",
    worker,
  };
  const chip = { id: "chip", type: "notification", startedAt: at, source: { kind: "x" } };
  harness.items = [{ item: { ...chip, ledgerTask: { ...ledgerTask, createdAt: at } } }];
  const scout = { botId: "scout", role: "member", name: "Scout", environmentId: env };
  view.member = {
    ...scout,
    sessionThreadId: "thread-scout",
    state: "active",
  } as unknown as BotProfile;
  await render();
  expect(harness.itemReads.at(-1)).toBe("thread-scout");
  const sources = goatBotActivitySources({ ...view.session, botEnvironmentId: env, taskId: null });
  expect(sources).toMatchObject([{ kind: "local", refs: [{ threadId: worker.threadId }] }]);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("reads answers as the server recorded them, and sends a card's answer with its task and question", async () => {
  const env = EnvironmentId.make("answer-references");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.supportsTaskThreads = true;
  // The main chat, as the screen opens it.
  view.taskId = null;
  harness.listedTaskIds = ["task-1"];
  harness.items = typedAnswer("q1");
  const sent: unknown[] = [];
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.text === "Clear") sent.push(args.input);
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  // The task's card names the typed message as the question's answer.
  expect(
    view.session.rows.find((row) => row.kind === "bot" && row.text.startsWith("Which cache")),
  ).toMatchObject({
    answer: "Use the staging cache",
  });
  // A refused pick stays what the person said, though it reads as a choice, and the question
  // keeps its choices.
  harness.items = typedAnswer(null, "Keep");
  await render();
  expect(
    view.session.rows.find((row) => row.kind === "bot" && row.text.startsWith("Which cache")),
  ).toMatchObject({
    options: ["Keep", "Clear"],
  });
  expect(view.session.rows.some((row) => row.kind === "user" && row.text === "Keep")).toBe(true);
  await act(async () => {
    expect(
      view.session.onAnswer("Clear", ChannelTaskId.make("task-1"), ChannelQuestionId.make("q1")),
    ).toBe(true);
  });
  await act(async () => {});
  expect(sent).toMatchObject([{ intent: "answer", taskId: "task-1", questionId: "q1" }]);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("keeps the main chat to conversation where the work list opens the bot's tasks", async () => {
  harness.environments = [environment("env")];
  harness.botRef = bot(EnvironmentId.make("env"));
  harness.supportsTaskThreads = true;
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  harness.listedTaskIds = ["task-1"];
  await render();
  expect(
    view.session.rows.map((row) => (row.kind === "day" ? "day" : `${row.kind}:${row.id}`)),
  ).toEqual(["day", "user:in", "bot:ack"]);
  harness.listedTaskIds = [];
  await render();
  expect(view.session.rows.some((row) => row.kind === "task")).toBe(true);
});

it("refreshes the work list per finished record or chip move (card or not), not per streamed chunk", async () => {
  harness.environments = [environment("env")];
  harness.botRef = bot(EnvironmentId.make("env"));
  harness.supportsTaskThreads = true;
  const [input, ack, card] = conversation({ environmentId: "env", threadId: "worker-1" });
  const reply = (text: string, streaming: boolean) =>
    ({ ...ack, sourceItemId: "reply", item: { ...ack!.item, text, streaming } }) as typeof ack;
  const chip = card!.item as Extract<NonNullable<typeof ack>["item"], { type: "notification" }>;
  const moved = {
    ...card!,
    item: { ...chip, ledgerTask: { ...chip.ledgerTask!, taskVersion: 2 } },
  };
  const items = [input!, ack!, card!];
  const steps = [[reply("Look", true)], [reply("Looking", true)], [reply("Looked.", false)]];
  harness.items = items;
  await render();
  harness.refresh.mockClear();
  const counts: number[] = [];
  for (const step of [
    ...steps.map((tail) => [...items, ...tail]),
    [input!, ack!, moved, reply("Looked.", false)],
  ]) {
    harness.items = step;
    await render();
    counts.push(harness.refresh.mock.calls.length);
  }
  expect(counts).toEqual([0, 0, 1, 2]);
});

it("draws the conversation behind its own model sheet, with no ensure, send, typing or refresh there, and lets a blur release it", async () => {
  harness.environments = [environment("env")];
  harness.botRef = bot(EnvironmentId.make("env"));
  harness.supportsTaskThreads = true;
  const [input, ack, card] = conversation({ environmentId: "env", threadId: "worker-1" });
  const chip = card!.item as Extract<NonNullable<typeof ack>["item"], { type: "notification" }>;
  const moved = { ...card!, item: { ...chip, ledgerTask: { ...chip.ledgerTask!, taskVersion: 2 } } };
  const shown = () => view.session.rows.map((row) => (row.kind === "day" ? "day" : `${row.kind}:${row.id}`));
  harness.items = [input!, ack!, card!];
  view.ownSheet = { routeKey: "bot-route", coveringOwner: null };
  await render();
  const focusedRows = shown();
  expect(focusedRows.length).toBeGreaterThan(1);
  expect(view.session.canSend).toBe(true);
  const own = view.session.settingsOwnerId;
  const ensures = harness.run.mock.calls.length;
  harness.refresh.mockClear();
  // The Reasoning sheet this chat presented covers it: the same conversation stays drawn; nothing acts for it.
  view.visible = false;
  view.ownSheet = { routeKey: "bot-route", coveringOwner: own };
  await render();
  expect(view.session.behindOwnSheet).toBe(true);
  expect(shown()).toEqual(focusedRows);
  expect(harness.itemReads.at(-1)).toBe("bot");
  expect(view.session.canSend).toBe(false);
  expect(view.session.canType).toBe(false);
  // A task record moves under the sheet: drawn, but the work list waits for the chat to be in front.
  harness.items = [input!, ack!, moved];
  await render();
  expect(harness.itemReads.at(-1)).toBe("bot");
  expect(harness.refresh).not.toHaveBeenCalled();
  expect(harness.run.mock.calls.length).toBe(ensures);
  // The sheet closes: sending is back and the moved record refreshes the list once.
  view.visible = true;
  view.ownSheet = { routeKey: "bot-route", coveringOwner: null };
  await render();
  expect(view.session.canSend).toBe(true);
  expect(harness.refresh).toHaveBeenCalledTimes(1);
  // Leaving the chat any other way releases the conversation's reads (no thread is read any more).
  view.visible = false;
  await render();
  expect(view.session.behindOwnSheet).toBe(false);
  expect(harness.itemReads.at(-1)).toBeNull();
});

it("releases the chat behind its sheet when the sheet is another's, or the connection, permission or bot changes while covered", async () => {
  harness.environments = [environment("env")];
  harness.botRef = bot(EnvironmentId.make("env"));
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  view.ownSheet = { routeKey: "bot-route", coveringOwner: null };
  await render();
  const own = view.session.settingsOwnerId;
  const cover = async (coveringOwner: string | null) => {
    view.visible = false;
    view.ownSheet = { routeKey: "bot-route", coveringOwner };
    await render();
    return harness.itemReads.at(-1);
  };
  const focus = async () => {
    view.visible = true;
    view.ownSheet = { routeKey: "bot-route", coveringOwner: null };
    await render();
  };
  // A sheet another route, conversation or bot presented.
  for (const owner of [
    JSON.stringify(["goat-bot", "bot-route-2", "env", "bot", "main"]),
    JSON.stringify(["goat-bot", "bot-route", "env", "other-thread", "main"]),
    JSON.stringify(["goat-bot", "bot-route", "env", "bot", "scout"]),
  ]) {
    expect(await cover(owner)).toBeNull();
    expect(view.session.behindOwnSheet).toBe(false);
    await focus();
  }
  expect(await cover(own)).toBe("bot");
  // The computer reconnects under the sheet (a new generation): released, and it stays released
  // when the old generation's answer comes back late.
  harness.connection = AsyncResult.success({ phase: "connected", generation: 2 });
  await render();
  expect(view.session.behindOwnSheet).toBe(false);
  expect(harness.itemReads.at(-1)).toBeNull();
  harness.connection = null;
  await render();
  expect(view.session.behindOwnSheet).toBe(false);
  expect(harness.itemReads.at(-1)).toBeNull();
  await focus();
  // Operate permission goes while covered.
  expect(await cover(own)).toBe("bot");
  harness.permitted = false;
  await render();
  expect(view.session.behindOwnSheet).toBe(false);
  expect(harness.itemReads.at(-1)).toBeNull();
  harness.permitted = true;
  await focus();
  // The bot is deleted while covered; its shell is still watched under the sheet.
  expect(await cover(own)).toBe("bot");
  harness.botShell = { deletedAt: "2026-12-16T00:00:00.000Z" };
  await render();
  expect(view.session.behindOwnSheet).toBe(false);
  expect(harness.itemReads.at(-1)).toBeNull();
});

it("on a host that takes no task-scoped input (GOAT 2), a task screen sends nothing rather than drop its task", async () => {
  const env = EnvironmentId.make("goat2-task");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  harness.supportsTaskThreads = true;
  harness.taskScopedIngest = false;
  view.taskId = ChannelTaskId.make("t-fix");
  await render();
  expect(view.session.canSend).toBe(false);
  expect(view.session.availability).toBe("permission");
  await act(async () => {
    expect(view.session.onSend("stop this")).toBe(false);
    expect(view.session.onAnswer("yes")).toBe(false);
  });
  expect(harness.run.mock.calls.some(([, , args]) => args.input?.text !== undefined)).toBe(false);
  // The main chat on the same host still sends.
  view.taskId = undefined;
  await render();
  expect(view.session.canSend).toBe(true);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});
