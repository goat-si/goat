import {
  AuthOrchestrationOperateScope,
  CommandId,
  EnvironmentId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult, type Atom } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { composerAttachmentUploadKey as uploadKey } from "../lib/composerAttachmentUploadQueue";
import { threadOutboxRetryDelayMs, type QueuedThreadMessage } from "./thread-outbox-model";
const state = vi.hoisted(() => ({
  draftText: "Keep this draft separate",
  cleanups: [] as Array<() => void>,
  delivery: null as {
    readonly drain: () => void;
    readonly dispose: () => void;
  } | null,
  start: vi.fn(),
  metadata: vi.fn(),
  runtime: vi.fn(),
  interaction: vi.fn(),
  prepare: vi.fn(),
  checkout: vi.fn(),
  randomHex: vi.fn((_byteLength: number) => "abcd"),
  modelUnavailable: vi.fn(() => false),
  familyMount: vi.fn(() => () => {}),
  threadShells: null as unknown as Atom.Writable<ReadonlyArray<unknown>>,
  manager: null as unknown as ReturnType<
    typeof import("./thread-outbox-manager").createThreadOutboxManager
  >,
  thread: {
    environmentId: "secondary",
    id: "thread",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
    runtimeMode: "full-access",
    interactionMode: "default",
    session: null,
  },
  config: {
    shellThreadFamilies: false,
    providers: [{ instanceId: "codex", driver: "codex", models: [] }],
    environment: { label: "Studio", capabilities: {} },
  },
}));
vi.mock("react-native", () => ({ Alert: { alert: vi.fn() } }));
const planSwitch = vi.hoisted(() => ({ on: false }));
vi.mock("@goat2/client/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return planSwitch.on;
  },
}));
vi.mock("@goat2/client-runtime/state/runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat2/client-runtime/state/runtime")>()),
  runAtomCommand: (_registry: unknown, command: (input: unknown) => unknown, input: unknown) =>
    command(input),
}));
vi.mock("./session", async () => {
  const { Atom } = await import("effect/reactivity");
  const { appAtomRegistry } = await import("./atom-registry");
  // A session's state is reduced to whether it grants the operate scope.
  const sessionStateAtom = Atom.family((_id: string) => Atom.make(false).pipe(Atom.keepAlive));
  const sessionHasScope = (granted: boolean, scope: string) =>
    granted && scope === AuthOrchestrationOperateScope;
  return {
    environmentSession: { sessionStateAtom },
    sessionHasScope,
    readEnvironmentScope: (environmentId: string, scope: string) =>
      sessionHasScope(appAtomRegistry.get(sessionStateAtom(environmentId)), scope),
  };
});
vi.mock("./projects", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentProjects: { projectsAtom: Atom.make([]) } };
});
vi.mock("./workspace", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    workspaceConnections: {
      environmentsAtom: Atom.make([{ environmentId: "secondary", connectionState: "connected" }]),
    },
  };
});
vi.mock("./server", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    serverEnvironment: { configValueAtom: Atom.family((_id: string) => Atom.make(state.config)) },
    environmentServerConfigsAtom: Atom.make(new Map([["secondary", state.config]])),
  };
});
vi.mock("./threads", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  state.threadShells = Atom.make<ReadonlyArray<unknown>>([state.thread]).pipe(Atom.keepAlive);
  return {
    threadEnvironment: {
      startTurn: state.start,
      updateMetadata: state.metadata,
      setRuntimeMode: state.runtime,
      setInteractionMode: state.interaction,
    },
    environmentThreadShells: { threadShellsAtom: state.threadShells },
    threadFamilies: {
      mount: state.familyMount,
      familyAtom: () => Atom.make(AsyncResult.success({})),
      refresh: vi.fn(),
    },
    environmentThreadDetails: { stateAtom: () => Atom.make(null) },
  };
});
vi.mock("./git", () => ({ gitEnvironment: { preparePullRequestThread: state.checkout } }));
vi.mock("../lib/modelOptions", () => ({ isModelSelectionUnavailable: state.modelUnavailable }));
vi.mock("../lib/uuid", () => ({
  uuidv4: () => "uuid",
  randomHex: (byteLength: number) => state.randomHex(byteLength),
}));
vi.mock("../lib/attachmentUpload", () => ({ prepareTurnAttachments: state.prepare }));
vi.mock("./thread-outbox", async () => {
  const { createThreadOutboxManager } = await import("./thread-outbox-manager");
  const { appAtomRegistry } = await import("./atom-registry");
  state.manager = createThreadOutboxManager({
    registry: appAtomRegistry,
    storage: {
      load: async () => ({ messages: [], errors: [] }),
      write: async () => {},
      remove: async () => {},
    },
  });
  return {
    threadOutboxManager: state.manager,
    threadOutboxRevision: (id: MessageId) => state.manager.revisionOf(id),
    confirmThreadOutboxMessageQueued: (message: QueuedThreadMessage) =>
      state.manager.confirmQueued(message),
    updateThreadOutboxMessage: (message: QueuedThreadMessage, revision?: number) =>
      state.manager.update(message, revision),
  };
});
vi.mock("./thread-outbox-removal", () => ({
  removeThreadOutboxMessage: (message: QueuedThreadMessage, revision?: number) =>
    state.manager.remove(message, revision),
}));
vi.mock("./use-thread-outbox", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    editingQueuedMessageIdsAtom: Atom.make({}).pipe(Atom.keepAlive),
    dispatchingQueuedMessageIdAtom: Atom.make<MessageId | null>(null).pipe(Atom.keepAlive),
    retryingQueuedMessageIdsAtom: Atom.make({}).pipe(Atom.keepAlive),
    threadOutboxShellStatusesAtom: Atom.make(new Map([["secondary", "live"]])),
  };
});
vi.mock("./use-composer-drafts", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    composerDraftsAtom: Atom.make({}),
    removeDeliveredCloudQueuedMessage: async () => {},
    appendComposerDraftAttachments: vi.fn(),
    flushComposerDrafts: vi.fn(),
    getComposerDraftSnapshot: vi.fn(() => ({ text: state.draftText, attachments: [] })),
    mergeComposerDraftContent: vi.fn(async (_key: string, input: { text: string }) => {
      state.draftText += `\n${input.text}`;
    }),
    replaceComposerDraftAttachments: vi.fn(),
    undoComposerDraftMerge: vi.fn(),
    updateComposerDraftSettings: vi.fn(),
    waitForComposerDraftsLoaded: vi.fn(),
  };
});

import { appAtomRegistry } from "./atom-registry";
import { environmentSession } from "./session";
import { dispatchingQueuedMessageIdAtom, editingQueuedMessageIdsAtom } from "./use-thread-outbox";
import { uncertainQueuedMessageIdsAtom } from "./threadOutboxUncertain";
import { createThreadOutboxDelivery } from "./threadOutboxDelivery";
import { composerAttachmentUploadsAtom } from "./composer-attachment-upload-states";
import { workspaceConnections } from "./workspace";
import { queuedMessageWaitReasonsAtom } from "./threadOutboxWaitReasons";
const message = (overrides: Partial<QueuedThreadMessage> = {}): QueuedThreadMessage => ({
  environmentId: EnvironmentId.make("secondary"),
  threadId: ThreadId.make("thread"),
  commandId: CommandId.make("command"),
  messageId: MessageId.make("message"),
  text: "Keep this queued",
  attachments: [],
  createdAt: "2026-09-05T00:00:00.000Z",
  ...overrides,
});
const remaining = () =>
  Object.values(appAtomRegistry.get(state.manager.queuedMessagesByThreadKeyAtom)).flat();

it("delivers another thread while the first thread is waiting on an upload", async () => {
  setOperateGrant("secondary", true);
  const first = message();
  const second = message({
    threadId: ThreadId.make("other-thread"),
    messageId: MessageId.make("other-message"),
    commandId: CommandId.make("other-command"),
  });
  appAtomRegistry.set(state.threadShells, [state.thread, { ...state.thread, id: "other-thread" }]);
  await state.manager.enqueue(first);
  await state.manager.enqueue(second);
  const upload = Promise.withResolvers<{
    status: "ready";
    attachments: [];
    draftAttachments: [];
    pendingAttachmentIds: [];
  }>();
  state.prepare.mockImplementationOnce(() => upload.promise);
  startDelivery();
  try {
    await vi.waitFor(() => expect(state.start).toHaveBeenCalledOnce());
    expect(state.start.mock.calls[0]?.[0].input.threadId).toBe("other-thread");
  } finally {
    upload.resolve({
      status: "ready",
      attachments: [],
      draftAttachments: [],
      pendingAttachmentIds: [],
    });
  }
});

function setOperateGrant(environmentId: string, granted: boolean): void {
  // The mocked session atom holds the grant itself (see the ./session mock).
  const sessionAtom = environmentSession.sessionStateAtom(EnvironmentId.make(environmentId));
  appAtomRegistry.set(sessionAtom as unknown as Atom.Writable<boolean>, granted);
}

function runDrain() {
  const settled = Promise.withResolvers<void>();
  const release = appAtomRegistry.subscribe(dispatchingQueuedMessageIdAtom, (id) => {
    if (id === null) settled.resolve();
  });
  startDelivery();
  return settled.promise.finally(release);
}

/** Starts the service once per test; later calls run another drain pass. */
function startDelivery(): void {
  if (state.delivery !== null) {
    state.delivery.drain();
    return;
  }
  const delivery = createThreadOutboxDelivery();
  state.delivery = delivery;
  state.cleanups.push(() => {
    delivery.dispose();
    state.delivery = null;
  });
}

beforeEach(() => {
  planSwitch.on = false;
  state.config.providers = [{ instanceId: "codex", driver: "codex", models: [] }];
  setOperateGrant("primary", true);
  setOperateGrant("secondary", false);
  state.draftText = "Keep this draft separate";
  state.config.shellThreadFamilies = false;
  state.modelUnavailable.mockReset().mockReturnValue(false);
  state.familyMount.mockReset().mockReturnValue(() => {});
  appAtomRegistry.set(state.threadShells, [state.thread]);
  appAtomRegistry.set(state.manager.queuedMessagesByThreadKeyAtom, {});
  appAtomRegistry.set(dispatchingQueuedMessageIdAtom, null);
  appAtomRegistry.set(editingQueuedMessageIdsAtom, {});
  for (const command of [
    state.start,
    state.metadata,
    state.runtime,
    state.interaction,
    state.checkout,
  ]) {
    command.mockReset().mockResolvedValue(AsyncResult.success(undefined));
  }
  state.start.mockResolvedValue(AsyncResult.success({}));
  state.prepare.mockReset().mockImplementation(async ({ attachments }) => ({
    status: "ready",
    attachments: [],
    draftAttachments: attachments,
    pendingAttachmentIds: [],
  }));
});

describe("queued PR checkout", () => {
  const queuedPullRequest = () =>
    message({
      threadId: ThreadId.make("new-pr-thread"),
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
      creation: {
        projectId: ProjectId.make("project"),
        projectCwd: "/repo",
        workspaceMode: "worktree",
        branch: "fork/feature",
        worktreePath: null,
        pullRequestReference: "https://github.com/acme/repo/pull/123",
      },
    });
  const preparedCheckout = {
    branch: "pr-123",
    worktreePath: "/repo/.t3/worktrees/pr-123",
    isOnPullRequestHead: true,
  };

  it("waits for the provider's PR checkout and launches in that worktree", async () => {
    setOperateGrant("secondary", true);
    await state.manager.enqueue(queuedPullRequest());
    const started = Promise.withResolvers<void>();
    const checkout =
      Promise.withResolvers<AsyncResult.AsyncResult<typeof preparedCheckout, Error>>();
    state.checkout.mockImplementationOnce(() => {
      started.resolve();
      return checkout.promise;
    });
    const drained = runDrain();
    await started.promise;
    expect(state.start).not.toHaveBeenCalled();
    expect(state.checkout).toHaveBeenCalledWith({
      environmentId: "secondary",
      input: { cwd: "/repo", reference: "https://github.com/acme/repo/pull/123", mode: "worktree" },
    });
    checkout.resolve(AsyncResult.success(preparedCheckout));
    await drained;
    expect(state.start).toHaveBeenCalledOnce();
    const bootstrap = state.start.mock.calls[0]?.[0].input.bootstrap;
    expect(bootstrap.createThread).toMatchObject({
      branch: "pr-123",
      worktreePath: preparedCheckout.worktreePath,
    });
    expect(bootstrap.prepareWorktree).toBeUndefined();
    expect(remaining()).toEqual([]);
  });

  it("keeps the PR source queued on a transport failure without starting the agent", async () => {
    setOperateGrant("secondary", true);
    const queued = queuedPullRequest();
    await state.manager.enqueue(queued);
    state.checkout.mockResolvedValueOnce(
      AsyncResult.failure(Cause.fail(new Error("Socket is not connected"))),
    );
    await runDrain();
    expect(state.start).not.toHaveBeenCalled();
    expect(remaining()).toEqual([queued]);
  });

  it("stops launch if operation access is revoked while checking out the PR", async () => {
    setOperateGrant("secondary", true);
    const queued = queuedPullRequest();
    await state.manager.enqueue(queued);
    state.checkout.mockImplementationOnce(async () => {
      setOperateGrant("secondary", false);
      return AsyncResult.success(preparedCheckout);
    });
    await runDrain();
    expect(state.start).not.toHaveBeenCalled();
    expect(remaining()).toEqual([queued]);
  });

  it("does not launch a stale task edited while the PR checkout was running", async () => {
    setOperateGrant("secondary", true);
    const queued = queuedPullRequest();
    await state.manager.enqueue(queued);
    const edited = { ...queued, text: "Updated instructions" };
    state.checkout.mockImplementationOnce(async () => {
      await state.manager.update(edited);
      return AsyncResult.success(preparedCheckout);
    });
    await runDrain();
    expect(state.start).not.toHaveBeenCalled();
    expect(remaining()).toEqual([edited]);
  });
});
afterEach(() => {
  state.cleanups.splice(0).forEach((cleanup) => cleanup());
});

describe("queued task operation access", () => {
  it.each(["message", "creation", "compaction", "interruption"])(
    "parks an unknown %s result even if the session grant disappeared before the failure",
    async (kind) => {
      setOperateGrant("secondary", true);
      const queued = message(
        kind === "creation"
          ? {
              threadId: ThreadId.make("new-thread"),
              modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
              creation: {
                projectId: ProjectId.make("project"),
                projectCwd: "/repo",
                workspaceMode: "local",
                branch: null,
                worktreePath: null,
              },
            }
          : kind === "compaction"
            ? { compactBeforeSend: true, dispatchMode: "queue" }
            : {},
      );
      await state.manager.enqueue(queued);
      state.start.mockImplementationOnce(async () => {
        setOperateGrant("secondary", false);
        if (kind === "interruption") return AsyncResult.failure(Cause.interrupt());
        return AsyncResult.failure(Cause.fail({ _tag: "Goat2ResultUnknownError" }));
      });
      await runDrain();
      expect(state.start.mock.calls[0]?.[0].input.resendAfterSocketLoss).toBe(false);
      setOperateGrant("secondary", true);
      startDelivery();
      expect(appAtomRegistry.get(dispatchingQueuedMessageIdAtom)).toBeNull();
      expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[queued.messageId]).toBe(true);
      expect(state.start).toHaveBeenCalledOnce();
      expect(remaining()).toEqual([queued]);
      expect(state.draftText).toBe("Keep this draft separate");
    },
  );

  it("parks a connected read-only target, then delivers its unchanged queue after a grant", async () => {
    const queued = message();
    await state.manager.enqueue(queued);
    startDelivery();
    expect(state.start).not.toHaveBeenCalled();
    expect(state.prepare).not.toHaveBeenCalled();
    expect(remaining()).toEqual([queued]);
    setOperateGrant("secondary", true);
    await runDrain();
    expect(state.start).toHaveBeenCalledOnce();
    expect(remaining()).toEqual([]);
  });

  it("backs off instead of redelivering at once when a delivery hits a defect", async () => {
    setOperateGrant("secondary", true);
    const queued = message();
    await state.manager.enqueue(queued);
    // Awaited steps catch their own failures, so a defect in the delivery's own code is what
    // rejects a delivery.
    state.modelUnavailable.mockImplementationOnce(() => {
      throw new TypeError("Cannot read properties of undefined");
    });
    await runDrain();
    expect(state.modelUnavailable).toHaveBeenCalledOnce();
    expect(state.prepare).not.toHaveBeenCalled();
    expect(state.start).not.toHaveBeenCalled();
    expect(appAtomRegistry.get(dispatchingQueuedMessageIdAtom)).toBeNull();
    expect(remaining()).toEqual([queued]);
  });

  it("starts one delivery when mounting a thread family changes the rows mid-pass", async () => {
    setOperateGrant("secondary", true);
    state.config.shellThreadFamilies = true;
    const subAgentThread = { ...state.thread, id: "sub-agent" };
    // A cached family merges its rows into the shell list as soon as it is mounted.
    state.familyMount.mockImplementationOnce(() => {
      appAtomRegistry.set(state.threadShells, [state.thread, subAgentThread]);
      return () => {};
    });
    const queued = message({ threadId: ThreadId.make("sub-agent") });
    startDelivery();
    appAtomRegistry.set(editingQueuedMessageIdsAtom, { [queued.messageId]: true });
    await state.manager.enqueue(queued);
    const delivered = Promise.withResolvers<void>();
    const release = appAtomRegistry.subscribe(dispatchingQueuedMessageIdAtom, (id) => {
      if (id === null) delivered.resolve();
    });
    // Ending the edit wakes the drain through a registry notification, the path on which the
    // mount's synchronous row change notifies the drain again mid-pass.
    appAtomRegistry.set(editingQueuedMessageIdsAtom, {});
    await delivered.promise.finally(release);
    expect(state.start).toHaveBeenCalledOnce();
    expect(remaining()).toEqual([]);
  });

  it("holds a single dispatch slot while an upload is pending across repeated drains", async () => {
    setOperateGrant("secondary", true);
    const first = message();
    const second = message({
      messageId: MessageId.make("message-2"),
      commandId: CommandId.make("command-2"),
    });
    await state.manager.enqueue(first);
    await state.manager.enqueue(second);
    const uploading = Promise.withResolvers<void>();
    const upload = Promise.withResolvers<{
      status: "ready";
      attachments: [];
      draftAttachments: [];
      pendingAttachmentIds: [];
    }>();
    state.prepare.mockImplementationOnce(() => {
      uploading.resolve();
      return upload.promise;
    });
    const emptied = Promise.withResolvers<void>();
    const release = appAtomRegistry.subscribe(
      state.manager.queuedMessagesByThreadKeyAtom,
      (queues) => {
        if (Object.values(queues).flat().length === 0) emptied.resolve();
      },
    );
    startDelivery();
    await uploading.promise;
    startDelivery();
    startDelivery();
    expect(state.prepare).toHaveBeenCalledOnce();
    expect(state.start).not.toHaveBeenCalled();
    upload.resolve({
      status: "ready",
      attachments: [],
      draftAttachments: [],
      pendingAttachmentIds: [],
    });
    await emptied.promise.finally(release);
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(remaining()).toEqual([]);
  });

  it("stops the remaining settings and turn commands when an earlier update loses access", async () => {
    setOperateGrant("secondary", true);
    const queued = message({
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "different-model" },
      runtimeMode: "approval-required",
      interactionMode: "plan",
    });
    await state.manager.enqueue(queued);
    state.runtime.mockImplementationOnce(async () => {
      setOperateGrant("secondary", false);
      return AsyncResult.success(undefined);
    });
    await runDrain();
    expect(state.runtime).toHaveBeenCalledOnce();
    expect(state.interaction).not.toHaveBeenCalled();
    expect(state.prepare).not.toHaveBeenCalled();
    expect(state.start).not.toHaveBeenCalled();
    expect(remaining()).toEqual([queued]);
  });

  it.each([
    { isCreation: false, accepted: false },
    { isCreation: true, accepted: true },
  ])(
    "preserves a rejected queue but removes an accepted turn after access loss (new task: $isCreation, accepted: $accepted)",
    async ({ isCreation, accepted }) => {
      setOperateGrant("secondary", true);
      const queued = message(
        isCreation
          ? {
              threadId: ThreadId.make("new-thread"),
              modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
              creation: {
                projectId: ProjectId.make("project"),
                projectCwd: "/repo",
                workspaceMode: "local",
                branch: null,
                worktreePath: null,
              },
            }
          : {},
      );
      await state.manager.enqueue(queued);
      const started = Promise.withResolvers<void>();
      const delivery =
        Promise.withResolvers<AsyncResult.AsyncResult<{ readonly sequence?: number }, Error>>();
      state.start.mockImplementationOnce(() => {
        started.resolve();
        return delivery.promise;
      });
      const drained = runDrain();
      await started.promise;
      setOperateGrant("secondary", false);
      delivery.resolve(
        accepted
          ? AsyncResult.success({})
          : AsyncResult.failure(Cause.fail(new Error("This connection cannot control this task."))),
      );
      await drained;

      expect(remaining()).toEqual(accepted ? [] : [queued]);
      expect(state.draftText).toBe("Keep this draft separate");
      if (!accepted) {
        setOperateGrant("secondary", true);
        await runDrain();
        expect(state.start).toHaveBeenCalledTimes(2);
        expect(remaining()).toEqual([]);
        expect(state.draftText).toBe("Keep this draft separate");
      }
    },
  );

  it.each([
    { isCreation: false, uploadFails: false },
    { isCreation: true, uploadFails: false },
    { isCreation: false, uploadFails: true },
    { isCreation: true, uploadFails: true },
  ])(
    "keeps the message queued after upload revocation (new task: $isCreation, upload fails: $uploadFails)",
    async ({ isCreation, uploadFails }) => {
      setOperateGrant("secondary", true);
      const queued = message(
        isCreation
          ? {
              threadId: ThreadId.make("new-thread"),
              modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
              creation: {
                projectId: ProjectId.make("project"),
                projectCwd: "/repo",
                workspaceMode: "local",
                branch: null,
                worktreePath: null,
              },
            }
          : {},
      );
      await state.manager.enqueue(queued);
      state.prepare.mockImplementationOnce(async ({ attachments }) => {
        setOperateGrant("secondary", false);
        if (uploadFails) throw new Error("This connection cannot upload attachments.");
        return {
          status: "ready",
          attachments: [],
          draftAttachments: attachments,
          pendingAttachmentIds: [],
        };
      });
      await runDrain();
      expect(state.prepare).toHaveBeenCalledOnce();
      expect(state.start).not.toHaveBeenCalled();
      expect(remaining()).toEqual([queued]);
    },
  );
});
describe("compaction before a queued send", () => {
  const compactTurn = {
    commandId: "command:compact",
    message: {
      messageId: "message:compact",
      role: "user",
      text: "/compact",
      attachments: [],
      idleCompaction: "onReturn",
    },
    dispatchMode: "queue",
  };

  it("queues /compact ahead of the message and resends the same /compact on a retry", async () => {
    setOperateGrant("secondary", true);
    const queued = message({ compactBeforeSend: true, dispatchMode: "queue" });
    await state.manager.enqueue(queued);
    state.start
      .mockResolvedValueOnce(AsyncResult.success({}))
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Socket is not connected"))));
    await runDrain();
    expect(remaining()).toEqual([queued]);

    // A restarted app delivers the persisted message again.
    state.cleanups.splice(0).forEach((cleanup) => cleanup());
    await runDrain();
    expect(state.start.mock.calls.map(([call]) => call.input)).toEqual([
      expect.objectContaining(compactTurn),
      expect.objectContaining({ commandId: "command", dispatchMode: "queue" }),
      expect.objectContaining(compactTurn),
      expect.objectContaining({ commandId: "command", dispatchMode: "queue" }),
    ]);
    expect(remaining()).toEqual([]);
  });

  it("restores the draft if the captured bot chat disappears from the live shell", async () => {
    setOperateGrant("secondary", true);
    appAtomRegistry.set(state.threadShells, []);
    await state.manager.enqueue(message({ botSession: true,
      poolOwnerAtEnqueue: { clusterId: "cluster", nodeId: "secondary", generation: "3", rosterRevision: "4" } }));
    await runDrain();
    expect(state.start).not.toHaveBeenCalled();
    expect(state.draftText).toContain("Keep this queued");
    expect(remaining()).toEqual([]);
  });

  it.each([true, false])("recovers a missing card only when classification is unknown (%s)", async unknown => {
    setOperateGrant("secondary", true);
    appAtomRegistry.set(state.threadShells, []);
    const queued = { ...message(), classificationUnknown: unknown };
    await state.manager.enqueue(queued);
    await runDrain();
    startDelivery();
    expect(state.start).not.toHaveBeenCalled();
    expect(state.draftText).toBe("Keep this draft separate" + (unknown ? "\nKeep this queued" : ""));
    expect(remaining()).toEqual([]);
  });

  it("passes the tap reading to startTurn when the bot card appears during upload", async () => {
    setOperateGrant("secondary", true);
    const owner = { clusterId: "cluster", nodeId: "secondary", generation: "1", rosterRevision: "2" };
    await state.manager.enqueue(message({ classificationUnknown: true, poolOwnerAtEnqueue: owner }));
    state.prepare.mockImplementationOnce(async () => {
      appAtomRegistry.set(state.threadShells, [{ ...state.thread, source: { botSession: true } }]);
      return { status: "ready", attachments: [], draftAttachments: [], pendingAttachmentIds: [] };
    });
    await runDrain();
    expect(state.start.mock.calls[0]?.[0].queuedBotChat?.owner).toEqual(owner);
  });

  it("keeps the submitted bot owner on both turns through a compaction retry", async () => {
    setOperateGrant("secondary", true);
    appAtomRegistry.set(state.threadShells, [{ ...state.thread, source: { botSession: true } }]);
    const owner = { clusterId: "cluster", nodeId: "secondary", generation: "3", rosterRevision: "4" };
    await state.manager.enqueue(message({ compactBeforeSend: true, dispatchMode: "queue", poolOwnerAtEnqueue: owner }));
    state.start
      .mockResolvedValueOnce(AsyncResult.success({}))
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Socket is not connected"))));
    await runDrain();
    state.cleanups.splice(0).forEach((cleanup) => cleanup());
    await runDrain();
    expect(state.start.mock.calls.map(([call]) => [call.input.commandId, call.queuedBotChat])).toEqual([
      ["command:compact", { owner, botSession: true }], ["command", { owner, botSession: true }],
      ["command:compact", { owner, botSession: true }], ["command", { owner, botSession: true }],
    ]);
    expect(remaining()).toEqual([]);
  });

  it("keeps the message queued when access is revoked after compaction", async () => {
    setOperateGrant("secondary", true);
    const queued = message({ compactBeforeSend: true, dispatchMode: "queue" });
    await state.manager.enqueue(queued);
    state.start.mockImplementationOnce(async () => {
      setOperateGrant("secondary", false);
      return AsyncResult.success({});
    });
    await runDrain();
    expect(state.start).toHaveBeenCalledOnce();
    expect(state.start.mock.calls[0]?.[0].input).toMatchObject(compactTurn);
    expect(remaining()).toEqual([queued]);
  });

  it("holds the message when its /compact cannot be sent", async () => {
    setOperateGrant("secondary", true);
    const queued = message({ compactBeforeSend: true, dispatchMode: "queue" });
    await state.manager.enqueue(queued);
    state.start.mockResolvedValueOnce(
      AsyncResult.failure(Cause.fail(new Error("Socket is not connected"))),
    );
    await runDrain();
    expect(state.start).toHaveBeenCalledOnce();
    expect(state.start.mock.calls[0]?.[0].input).toMatchObject(compactTurn);
    expect(remaining()).toEqual([queued]);
  });
});

describe("a mode change the server refuses while a turn runs", () => {
  it("marks unsupported interaction mode refusals for a helpful message", async () => {
    planSwitch.on = true;
    setOperateGrant("secondary", true);
    state.config.providers[0] = { ...state.config.providers[0]!, showInteractionModeToggle: true } as typeof state.config.providers[0];
    const queued = message({ interactionMode: "plan" });
    await state.manager.enqueue(queued);
    state.interaction.mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error('Command "thread.interaction-mode.set" is not supported by this host'))));
    await runDrain();
    expect(appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId]).toEqual({ type: "plan-unavailable", machine: "Studio" });
    expect(remaining()).toEqual([queued]);
  });

  it("marks host permission_denied/not_allowed mode refusals for a helpful message", async () => {
    planSwitch.on = true;
    setOperateGrant("secondary", true);
    state.config.providers[0] = { ...state.config.providers[0]!, showInteractionModeToggle: true } as typeof state.config.providers[0];
    const queued = message({ interactionMode: "plan" });
    await state.manager.enqueue(queued);
    const refusal = Object.assign(new Error("this engine does not support Plan mode"), { cause: { code: "permission_denied", reason: "not_allowed" } });
    state.interaction.mockResolvedValueOnce(AsyncResult.failure(Cause.fail(refusal)));
    await runDrain();
    expect(appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId]).toEqual({ type: "plan-unavailable", machine: "Studio" });
    expect(remaining()).toEqual([queued]);
  });

  it("keeps the host's own reason for an unrelated not_allowed refusal, such as an archived bot", async () => {
    planSwitch.on = true;
    setOperateGrant("secondary", true);
    state.config.providers[0] = { ...state.config.providers[0]!, showInteractionModeToggle: true } as typeof state.config.providers[0];
    const queued = message({ interactionMode: "plan" });
    await state.manager.enqueue(queued);
    const archived = "this bot is archived; restore it before changing its settings";
    const refusal = Object.assign(new Error(archived), { cause: { code: "permission_denied", reason: "not_allowed" } });
    state.interaction.mockResolvedValueOnce(AsyncResult.failure(Cause.fail(refusal)));
    await runDrain();
    expect(appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId]).toBe(archived);
    expect(remaining()).toEqual([queued]);
  });
  it("keeps the host's reason for an unrelated refusal the adapter marks unsupported (review P2)", async () => {
    planSwitch.on = true;
    setOperateGrant("secondary", true);
    state.config.providers[0] = { ...state.config.providers[0]!, showInteractionModeToggle: true } as typeof state.config.providers[0];
    const queued = message({ interactionMode: "plan" });
    await state.manager.enqueue(queued);
    const archived = "This bot is archived. Restore it before changing its settings.";
    const refusal = Object.assign(new Error(archived), { detail: "unsupported", cause: { code: "permission_denied", reason: "not_allowed" } });
    state.interaction.mockResolvedValueOnce(AsyncResult.failure(Cause.fail(refusal)));
    await runDrain();
    expect(appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId]).toBe(archived);
  });
  it("regression goat#3558: the row shows the server's reason while refused and loses it when the message goes out", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    using _realTimers = { [Symbol.dispose]: () => vi.useRealTimers() };
    setOperateGrant("secondary", true);
    const queued = message({ runtimeMode: "approval-required" });
    await state.manager.enqueue(queued);
    const refusal =
      "This thread has a turn running, and changing its permission mode would end it. Wait for the turn to finish, or press Stop first.";
    state.runtime.mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error(refusal))));
    const reason = () => appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId];

    await runDrain();
    expect(state.start).not.toHaveBeenCalled();
    expect(remaining()).toEqual([queued]);
    expect(reason()).toBe(refusal);

    // The outbox's existing backoff (1, 2, 4, 8, 16 s, then every 16 s) retries the same command
    // id; once the turn has ended the server takes the mode change and the message goes out.
    const delivered = Promise.withResolvers<void>();
    const release = appAtomRegistry.subscribe(dispatchingQueuedMessageIdAtom, (id) => {
      if (id === null) delivered.resolve();
    });
    await vi.advanceTimersByTimeAsync(1_000);
    await delivered.promise.finally(release);
    expect(state.runtime.mock.calls.map(([call]) => call.input.commandId)).toEqual([
      "command:runtime-mode",
      "command:runtime-mode",
    ]);
    expect(state.start).toHaveBeenCalledOnce();
    expect(remaining()).toEqual([]);
    expect(reason()).toBeUndefined();
  });
});

describe("queued task whose launch reply is lost", () => {
  const queuedTask = (creation: Partial<NonNullable<QueuedThreadMessage["creation"]>> = {}) =>
    message({
      threadId: ThreadId.make("new-thread"),
      text: "My dictated idea",
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
      creation: {
        projectId: ProjectId.make("project"),
        projectCwd: "/repo",
        workspaceMode: "local",
        branch: null,
        worktreePath: null,
        ...creation,
      },
    });

  /** The server creates the thread, but the launch reply is lost; the thread then shows up. */
  async function loseLaunchReply(queued: QueuedThreadMessage, edit?: string): Promise<void> {
    setOperateGrant("secondary", true);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    state.cleanups.push(() => vi.useRealTimers());
    await state.manager.enqueue(queued);
    state.start.mockImplementationOnce(async () => {
      if (edit !== undefined) await state.manager.update({ ...queued, text: edit });
      return AsyncResult.failure(Cause.fail(new Error("Socket is not connected")));
    });
    await runDrain();
    expect(remaining()).toHaveLength(1);
    appAtomRegistry.set(state.threadShells, [state.thread, { ...state.thread, id: "new-thread" }]);
  }

  async function fireRetry(): Promise<void> {
    const settled = Promise.withResolvers<void>();
    const release = appAtomRegistry.subscribe(dispatchingQueuedMessageIdAtom, (id) => {
      if (id === null) settled.resolve();
    });
    vi.advanceTimersByTime(threadOutboxRetryDelayMs(1));
    await settled.promise.finally(release);
  }

  it("resends an unedited launch instead of handing its text back", async () => {
    await loseLaunchReply(queuedTask());
    await fireRetry();

    expect(state.draftText).toBe("Keep this draft separate");
    // The resend reuses the launch's command and message ids, so the server replays it.
    const [first, resent] = state.start.mock.calls.map(([call]) => call.input);
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(resent.commandId).toBe(first.commandId);
    expect(resent.message.messageId).toBe(first.message.messageId);
    expect(remaining()).toEqual([]);
  });

  it("hands back a task edited while its launch was in flight", async () => {
    await loseLaunchReply(queuedTask(), "Edited idea");
    await fireRetry();

    expect(state.draftText).toBe("Keep this draft separate\nEdited idea");
    expect(state.start).toHaveBeenCalledOnce();
    expect(remaining()).toEqual([]);
  });

  it("holds the resend while operation access is missing", async () => {
    await loseLaunchReply(queuedTask());
    setOperateGrant("secondary", false);
    vi.advanceTimersByTime(threadOutboxRetryDelayMs(1));
    expect(appAtomRegistry.get(dispatchingQueuedMessageIdAtom)).toBeNull();
    expect(state.start).toHaveBeenCalledOnce();
    expect(remaining()).toHaveLength(1);

    setOperateGrant("secondary", true);
    await runDrain();
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(state.draftText).toBe("Keep this draft separate");
    expect(remaining()).toEqual([]);
  });

  it("resends a pull request task in its launched worktree without checking out again", async () => {
    state.checkout.mockResolvedValueOnce(
      AsyncResult.success({
        branch: "pr-123",
        worktreePath: "/repo/.t3/worktrees/pr-123",
        isOnPullRequestHead: true,
      }),
    );
    await loseLaunchReply(
      queuedTask({
        workspaceMode: "worktree",
        branch: "fork/feature",
        pullRequestReference: "https://github.com/acme/repo/pull/123",
      }),
    );
    await fireRetry();

    expect(state.checkout).toHaveBeenCalledOnce();
    const [first, resent] = state.start.mock.calls.map(([call]) => call.input);
    expect(resent.bootstrap.createThread.worktreePath).toBe("/repo/.t3/worktrees/pr-123");
    expect(resent.bootstrap).toEqual(first.bootstrap);
    expect(remaining()).toEqual([]);
  });

  it("resends a new-worktree task with the worktree branch its lost launch asked for", async () => {
    // Every random draw differs: only a branch derived from the queued message survives a resend.
    let draw = 0;
    state.randomHex.mockImplementation((byteLength: number) => String(++draw).padStart(byteLength * 2, "0"));
    state.cleanups.push(() => state.randomHex.mockReset().mockReturnValue("abcd"));
    await loseLaunchReply(queuedTask({ workspaceMode: "worktree", branch: "main" }));
    await fireRetry();

    // The resend repeats the host command under the same commandId; the host replays it only for the same
    // arguments and refuses a changed branch with idempotency_conflict.
    const [first, resent] = state.start.mock.calls.map(([call]) => call.input);
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(first.bootstrap.prepareWorktree).toMatchObject({ projectCwd: "/repo", baseBranch: "main" });
    expect(resent.commandId).toBe(first.commandId);
    expect(resent.bootstrap).toEqual(first.bootstrap);
    expect(remaining()).toEqual([]);
  });

  it("gives two new-worktree tasks different worktree branches", async () => {
    setOperateGrant("secondary", true);
    const second = queuedTask({ workspaceMode: "worktree", branch: "main" });
    await state.manager.enqueue(queuedTask({ workspaceMode: "worktree", branch: "main" }));
    await runDrain();
    await state.manager.enqueue({
      ...second,
      threadId: ThreadId.make("new-thread-2"),
      messageId: MessageId.make("message-2"),
      commandId: CommandId.make("command-2"),
    });
    await runDrain();

    const branches = state.start.mock.calls.map(([call]) => call.input.bootstrap.prepareWorktree.branch);
    expect(branches).toHaveLength(2);
    expect(branches[0]).toMatch(/^goat\/[0-9a-f]{8}$/);
    expect(branches[1]).toMatch(/^goat\/[0-9a-f]{8}$/);
    expect(branches[0]).not.toBe(branches[1]);
  });
});

describe("queued delivery timing", () => {
  /** Runs `change`, then resolves once the delivery it starts has settled. */
  async function deliveryAfter(change: () => void): Promise<void> {
    const settled = Promise.withResolvers<void>();
    const release = appAtomRegistry.subscribe(dispatchingQueuedMessageIdAtom, (id) => {
      if (id === null) settled.resolve();
    });
    change();
    expect(appAtomRegistry.get(dispatchingQueuedMessageIdAtom)).not.toBeNull();
    await settled.promise.finally(release);
  }

  it("waits for the composer's upload of a sent attachment instead of uploading it again", async () => {
    setOperateGrant("secondary", true);
    const photo = {
      id: "photo-1",
      type: "image" as const,
      name: "photo.png",
      mimeType: "image/png",
      sizeBytes: 3,
      previewUri: "file:///photo.png",
      fileUri: "file:///photo.png",
    };
    const key = uploadKey(message().environmentId, "photo-1");
    appAtomRegistry.set(composerAttachmentUploadsAtom, {
      [key]: { status: "uploading", progress: 0.5 },
    });
    state.cleanups.push(() => appAtomRegistry.set(composerAttachmentUploadsAtom, {}));
    await state.manager.enqueue(message({ attachments: [photo] }));
    startDelivery();
    expect(appAtomRegistry.get(dispatchingQueuedMessageIdAtom)).toBeNull();

    await deliveryAfter(() =>
      appAtomRegistry.set(composerAttachmentUploadsAtom, {
        [key]: { status: "ready" },
      }),
    );
    expect(state.prepare).toHaveBeenCalledOnce();
    expect(state.start).toHaveBeenCalledOnce();
    expect(remaining()).toEqual([]);
  });

  it("sends at once when its environment reconnects instead of waiting out the backoff", async () => {
    setOperateGrant("secondary", true);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    state.cleanups.push(() => vi.useRealTimers());
    const environments = workspaceConnections.environmentsAtom as unknown as Atom.Writable<
      ReadonlyArray<{ environmentId: string; connectionState: string }>
    >;
    const connected = [{ environmentId: "secondary", connectionState: "connected" }];
    state.cleanups.push(() => appAtomRegistry.set(environments, connected));
    await state.manager.enqueue(message());
    state.start.mockResolvedValueOnce(
      AsyncResult.failure(Cause.fail(new Error("Socket is not connected"))),
    );
    await runDrain();
    expect(state.start).toHaveBeenCalledOnce();

    appAtomRegistry.set(environments, [
      { environmentId: "secondary", connectionState: "disconnected" },
    ]);
    await deliveryAfter(() => appAtomRegistry.set(environments, connected));
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(remaining()).toEqual([]);
  });
});

describe("bounded queued upload retries", () => {
  it("stops after five failed upload attempts and keeps the queued message visible", async () => {
    setOperateGrant("secondary", true);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    state.cleanups.push(() => vi.useRealTimers());
    const queued = message();
    await state.manager.enqueue(queued);
    state.prepare.mockRejectedValue(new Error("Socket is not connected"));
    await runDrain();
    await vi.advanceTimersByTimeAsync(120_000);
    expect(state.prepare).toHaveBeenCalledTimes(5);
    expect(remaining()).toEqual([queued]);
    expect(appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId]).toBeDefined();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("removes its retry timer when the queued message disappears", async () => {
    setOperateGrant("secondary", true);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    state.cleanups.push(() => vi.useRealTimers());
    const queued = message();
    await state.manager.enqueue(queued);
    state.prepare.mockRejectedValue(new Error("Socket is not connected"));
    await runDrain();
    expect(vi.getTimerCount()).toBe(1);
    await state.manager.remove(queued);
    expect(vi.getTimerCount()).toBe(0);
  });
});

it("manual retry after exhaustion starts another upload and sends after recovery", async () => {
  const { retryQueuedMessage } = await import("./threadOutboxRetryRequests");
  setOperateGrant("secondary", true);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  state.cleanups.push(() => vi.useRealTimers());
  const queued = message();
  await state.manager.enqueue(queued);
  state.prepare.mockRejectedValue(new Error("Socket is not connected"));
  await runDrain();
  await vi.advanceTimersByTimeAsync(120_000);
  expect(state.prepare).toHaveBeenCalledTimes(5);
  state.prepare.mockImplementation(async ({ attachments }) => ({
    status: "ready",
    attachments: [],
    draftAttachments: attachments,
    pendingAttachmentIds: [],
  }));
  const settled = Promise.withResolvers<void>();
  const release = appAtomRegistry.subscribe(dispatchingQueuedMessageIdAtom, (id) => {
    if (id === null) settled.resolve();
  });
  retryQueuedMessage(queued.messageId);
  await settled.promise.finally(release);
  expect(state.prepare).toHaveBeenCalledTimes(6);
  expect(remaining()).toEqual([]);
});

it("does not recreate a retry timer when an in-flight removed message fails", async () => {
  setOperateGrant("secondary", true);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  state.cleanups.push(() => vi.useRealTimers());
  const started = Promise.withResolvers<void>();
  const failed = Promise.withResolvers<never>();
  const queued = message();
  await state.manager.enqueue(queued);
  state.prepare.mockImplementation(() => {
    started.resolve();
    return failed.promise;
  });
  const delivered = runDrain();
  await started.promise;
  await state.manager.remove(queued);
  failed.reject(new Error("Socket is not connected"));
  await delivered;
  expect(vi.getTimerCount()).toBe(0);
  expect(appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId]).toBeUndefined();
});

it("limits persistent native upload failures to five and permits manual recovery", async () => {
  const { retryQueuedMessage } = await import("./threadOutboxRetryRequests");
  setOperateGrant("secondary", true);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  state.cleanups.push(() => vi.useRealTimers());
  const attachment = {
    id: "file",
    type: "image" as const,
    name: "file.png",
    mimeType: "image/png",
    sizeBytes: 3,
    fileUri: "file:///file.png",
    previewUri: "file:///file.png",
  };
  const queued = message({ attachments: [attachment] });
  const nativeUpload = vi.fn().mockRejectedValue(new Error("Socket is not connected"));
  state.prepare.mockImplementation(async ({ attachments }) => {
    await nativeUpload();
    return {
      status: "ready",
      attachments: [],
      draftAttachments: attachments,
      pendingAttachmentIds: [],
    };
  });
  await state.manager.enqueue(queued);
  await runDrain();
  await vi.advanceTimersByTimeAsync(120_000);
  expect(nativeUpload).toHaveBeenCalledTimes(5);
  expect(remaining()).toEqual([queued]);
  expect(appAtomRegistry.get(queuedMessageWaitReasonsAtom)[queued.messageId]).toBeDefined();
  nativeUpload.mockResolvedValue("uploaded");
  const settled = Promise.withResolvers<void>();
  const release = appAtomRegistry.subscribe(dispatchingQueuedMessageIdAtom, (id) => {
    if (id === null) settled.resolve();
  });
  retryQueuedMessage(queued.messageId);
  await settled.promise.finally(release);
  expect(nativeUpload).toHaveBeenCalledTimes(6);
  expect(remaining()).toEqual([]);
});

it("sends after a transient upload failure on the next automatic attempt", async () => {
  setOperateGrant("secondary", true);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  state.cleanups.push(() => vi.useRealTimers());
  const queued = message();
  await state.manager.enqueue(queued);
  state.prepare.mockRejectedValueOnce(new Error("Socket is not connected"));
  await runDrain();
  await vi.advanceTimersByTimeAsync(threadOutboxRetryDelayMs(1));
  expect(state.prepare).toHaveBeenCalledTimes(2);
  expect(state.start).toHaveBeenCalledOnce();
  expect(remaining()).toEqual([]);
});

it("reconnect resets the upload attempt limit", async () => {
  setOperateGrant("secondary", true);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  state.cleanups.push(() => vi.useRealTimers());
  const environments = workspaceConnections.environmentsAtom as unknown as Atom.Writable<
    ReadonlyArray<{ environmentId: string; connectionState: string }>
  >;
  const connected = [{ environmentId: "secondary", connectionState: "connected" }];
  state.cleanups.push(() => appAtomRegistry.set(environments, connected));
  const queued = message();
  await state.manager.enqueue(queued);
  state.prepare.mockRejectedValue(new Error("Socket is not connected"));
  await runDrain();
  await vi.advanceTimersByTimeAsync(120_000);
  expect(state.prepare).toHaveBeenCalledTimes(5);
  appAtomRegistry.set(environments, [
    { environmentId: "secondary", connectionState: "disconnected" },
  ]);
  appAtomRegistry.set(environments, connected);
  await vi.advanceTimersByTimeAsync(120_000);
  expect(state.prepare).toHaveBeenCalledTimes(10);
  expect(remaining()).toEqual([queued]);
});


it("does not force Build on a Plan thread when the provider omits the mode toggle", async () => {
  setOperateGrant("secondary", true);
  appAtomRegistry.set(state.threadShells, [{ ...state.thread, interactionMode: "plan" }]);
  await state.manager.enqueue(message({ interactionMode: "default" }));
  await runDrain();
  expect(state.start).toHaveBeenCalledOnce();
  expect(state.interaction).not.toHaveBeenCalled();
});

it("sends a queued Plan message as default, with no mode change, while Plan mode is off", async () => {
  setOperateGrant("secondary", true);
  state.config.providers[0] = { ...state.config.providers[0]!, showInteractionModeToggle: true } as typeof state.config.providers[0];
  await state.manager.enqueue(message({ interactionMode: "plan" }));
  await runDrain();
  expect(state.interaction).not.toHaveBeenCalled();
  expect(state.start).toHaveBeenCalledOnce();
  expect(state.start).not.toHaveBeenCalledWith(expect.objectContaining({ input: expect.objectContaining({ interactionMode: "plan" }) }));
});
