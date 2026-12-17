import { fallbackTranslate } from "../../i18n/safeGT";
import { makeThreadShellFixture } from "../../test-fixtures";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import {
  AuthOrchestrationOperateScope,
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  ThreadId,
  type ThreadTitleRegenerationOutcome,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  connectedEnvironmentIds: [] as EnvironmentId[],
  pendingOrder: null as object | null,
  dropBusy: false,
  failedAction: null as string | null,
  titleOutcome: null as ThreadTitleRegenerationOutcome | null,
  archivedRefreshes: [] as string[],
  scopes: new Map<string, Set<string>>(),
  shells: [] as EnvironmentThreadShell[],
  hiddenBotThreadKeys: new Set<string>() as ReadonlySet<string>,
  requests: [] as {
    action: string;
    environmentId: string;
    input: { threadId: string; orderKey?: string; snoozedUntil?: string; reason?: string };
  }[],
  dialogs: [] as { onConfirm: () => void }[],
  alerts: [] as {
    title: string;
    buttons?: { text: string; onPress?: () => void }[];
  }[],
  afterRequest: undefined as (() => void) | undefined,
  unsettleValue: undefined as unknown,
  heldActions: new Map<string, Promise<void>>(),
}));

vi.mock("react", async (importOriginal) => ({
  ...await importOriginal<typeof import("react")>(),
  use: () => fallbackTranslate,
  useCallback: (callback: unknown) => callback,
  useRef: (current: unknown) => ({ current }),
}));
vi.mock("../../lib/useStableCallback", () => ({
  useStableCallback: (callback: unknown) => callback,
}));
vi.mock("react-native", () => ({
  Alert: {
    alert: (title: string, _message: string, buttons?: { text: string; onPress?: () => void }[]) =>
      state.alerts.push({ title, buttons }),
  },
}));
vi.mock("expo-haptics", () => ({
  impactAsync: async () => {},
  ImpactFeedbackStyle: { Light: "light" },
}));
vi.mock("../../components/ui/Dialog", () => ({
  alert: (title: string, _message: string, buttons?: { text: string; onPress?: () => void }[]) =>
    state.alerts.push({ title, buttons }),
  confirm: (dialog: { onConfirm: () => void }) => state.dialogs.push(dialog),
}));
vi.mock("../archive/useArchivedThreadSnapshots", () => ({
  refreshArchivedThreadsForEnvironment: (environmentId: string) => {
    state.archivedRefreshes.push(environmentId);
  },
}));
vi.mock("../../state/session", () => ({
  readEnvironmentScope: (environmentId: string, scope: string) =>
    state.scopes.get(environmentId)?.has(scope) === true,
  readEnvironmentScopeDenied: (environmentId: string, scope: string) =>
    state.scopes.get(environmentId)?.has(scope) !== true,
}));
vi.mock("../../state/presentation", () => ({
  connectedEnvironmentIdsAtom: "connected-environments",
}));
vi.mock("../../state/server", () => ({
  environmentServerConfigsAtom: "server-configs",
}));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {
    set: (_atom: string, value: boolean) => {
      state.dropBusy = value;
    },
    get: (atom: string) =>
      atom === "connected-environments"
        ? state.connectedEnvironmentIds
        : atom === "thread-drop-busy"
          ? state.dropBusy
          : atom === "thread-shells"
            ? state.shells
            : atom === "hidden-bot-thread-keys"
              ? state.hiddenBotThreadKeys
              : atom === "queued-thread-keys" || atom === "pending-sync"
                ? new Set<string>()
                : new Map(
                    [...state.scopes.keys()].map((environmentId) => [
                      environmentId,
                      {
                        environment: {
                          capabilities: {
                            threadSettlement: true,
                            threadSnooze: true,
                            threadPinning: true,
                            threadPinReorder: true,
                            threadActiveReorder: true,
                            threadTitleRegeneration: true,
                          },
                        },
                      },
                    ]),
                  ),
  },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: unknown) => command,
}));
vi.mock("../../state/use-thread-outbox", () => ({ queuedThreadKeysAtom: "queued-thread-keys" }));
vi.mock("../../state/use-composer-drafts", () => ({
  clearComposerDraft: vi.fn(),
  waitForComposerDraftsLoaded: vi.fn(async () => {}),
}));
vi.mock("../threads/goatBotThreadVisibility", () => ({
  hiddenGoatBotThreadKeysAtom: "hidden-bot-thread-keys",
}));
vi.mock("../../state/thread-order", () => ({
  threadDropBusyAtom: "thread-drop-busy",
  getPendingThreadOrder: () => state.pendingOrder,
  beginPendingThreadOrder: () => {
    state.pendingOrder = {};
    return {
      isPending: () => state.pendingOrder !== null,
      complete: () => {
        state.pendingOrder = null;
      },
      cancel: () => {
        state.pendingOrder = null;
      },
    };
  },
}));
vi.mock("../../state/hostSoftDelete", () => ({
  // useAtomCommand is the identity here: the delete dialog reads host_status.softDeleteReceipts through this.
  readHostSoftDeleteReceiptsCommand: async () => AsyncResult.success(null),
}));
vi.mock("../../state/threads", () => ({
  environmentThreadShells: { threadShellsAtom: "thread-shells" },
  threadEnvironment: {
    pendingSyncAtom: () => "pending-sync",
    ...Object.fromEntries(
      [
        "archive",
        "unarchive",
        "delete",
        "settle",
        "unsettle",
        "snooze",
        "unsnooze",
        "pin",
        "unpin",
        "reorderPin",
        "reorderActive",
        "updateMetadata",
        "regenerateTitle",
      ].map((action) => [
        action,
        async (request: {
          environmentId: string;
          input: { threadId: string; orderKey?: string };
        }) => {
          state.requests.push({ action, ...request });
          await state.heldActions.get(action);
          if (!state.scopes.get(request.environmentId)?.has(AuthOrchestrationOperateScope)) {
            return AsyncResult.failure(Cause.fail(new Error("Thread operation denied")));
          }
          if (action === state.failedAction)
            return AsyncResult.failure(Cause.fail(new Error("Server rejected action")));
          state.afterRequest?.();
          return AsyncResult.success(
            action === "regenerateTitle"
              ? state.titleOutcome
              : action === "unsettle"
                ? state.unsettleValue
                : undefined,
          );
        },
      ]),
    ),
  },
}));

import { dismissThreadUndoNotice, readThreadUndoNotice } from "./thread-undo-notice";
import { useThreadListActions } from "./useThreadListActions";

const primaryEnvironmentId = EnvironmentId.make("primary");
const otherEnvironmentId = EnvironmentId.make("other");

function makeThread(input: Partial<EnvironmentThreadShell> = {}): EnvironmentThreadShell {
  return makeThreadShellFixture({
    id: ThreadId.make("thread"),
    title: "Thread",
    environmentId: primaryEnvironmentId,
    projectId: ProjectId.make("project"),
    modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "model" },
    ...input,
  });
}

const mutationCases = [
  ["archiveThread", "archive"],
  ["settleThread", "settle"],
  ["unsettleThread", "unsettle"],
  ["snoozeThread", "snooze"],
  ["unsnoozeThread", "unsnooze"],
  ["pinThread", "pin"],
  ["unpinThread", "unpin"],
  ["regenerateThreadTitle", "regenerateTitle"],
] as const;

beforeEach(() => {
  state.connectedEnvironmentIds = [primaryEnvironmentId, otherEnvironmentId];
  state.failedAction = null;
  state.titleOutcome = null;
  state.archivedRefreshes = [];
  state.pendingOrder = null;
  state.dropBusy = false;
  state.scopes = new Map([
    [primaryEnvironmentId, new Set([AuthOrchestrationOperateScope])],
    [otherEnvironmentId, new Set<string>()],
  ]);
  state.requests = [];
  state.shells = [];
  state.hiddenBotThreadKeys = new Set();
  state.dialogs = [];
  state.alerts = [];
  state.afterRequest = undefined;
  state.unsettleValue = undefined;
  state.heldActions = new Map();
});

afterEach(() => {
  dismissThreadUndoNotice();
  vi.useRealTimers();
  vi.unstubAllEnvs();
});

it("reports a failed title generation as unsuccessful and allows another request", async () => {
  const actions = useThreadListActions();
  const thread = makeThread();
  state.titleOutcome = { status: "failed", message: "Model unavailable" };
  expect(await actions.regenerateThreadTitle(thread)).toBe(false);

  state.titleOutcome = { status: "renamed" };
  expect(await actions.regenerateThreadTitle(thread)).toBe(true);
});

describe("thread list operation permissions", () => {
  it.each(mutationCases)(
    "%s rejects a retained callback after its environment loses permission",
    async (handler) => {
      const actions = useThreadListActions();
      state.scopes.get(primaryEnvironmentId)!.clear();

      await actions[handler](makeThread(), "2099-01-01T00:00:00.000Z");

      expect(state.requests).toEqual([]);
    },
  );

  it.each(mutationCases)("%s requires the target environment's permission", async (handler) => {
    await useThreadListActions()[handler](
      makeThread({ environmentId: otherEnvironmentId }),
      "2099-01-01T00:00:00.000Z",
    );

    expect(state.requests).toEqual([]);
  });

  it("rechecks permission after a retained delete confirmation", async () => {
    useThreadListActions().confirmDeleteThread(makeThread());
    // The dialog opens once the host's soft delete setting is read.
    for (let i = 0; i < 10; i++) await Promise.resolve();
    const confirm = state.dialogs[0]?.onConfirm;
    expect(confirm).toBeTypeOf("function");
    state.scopes.get(primaryEnvironmentId)!.clear();

    await confirm!();

    expect(state.requests).toEqual([]);
  });
});

describe("pinned thread operation permissions", () => {
  it("never reorders a remote thread or writes its key while moving a local thread", async () => {
    const remote = makeThread({
      id: ThreadId.make("goat2-remote:studio:thread"),
      pinnedAt: "2026-09-02T00:00:00.000Z",
      pinOrderKey: "g",
    });
    const moved = makeThread({
      id: ThreadId.make("moved"),
      pinnedAt: "2026-09-02T00:00:00.000Z",
      pinOrderKey: "m",
    });
    const other = makeThread({
      id: ThreadId.make("local"),
      pinnedAt: "2026-09-02T00:00:00.000Z",
      pinOrderKey: "c",
    });
    state.shells = [other, remote, moved];
    const actions = useThreadListActions();
    expect(await actions.moveThread(remote, "up")).toBe(false);
    expect(state.requests).toEqual([]);
    expect(await actions.moveThread(moved, "up")).toBe(true);
    expect(state.requests).toHaveLength(1);
    expect(state.requests[0]?.input.threadId).toBe("moved");
    expect(state.requests[0]!.input.orderKey! < "c").toBe(true);
  });

  it("checks every materialization target before writing any keys", async () => {
    const moved = makeThread({ pinnedAt: "2026-09-02T00:00:00.000Z" });
    state.shells = [
      moved,
      makeThread({
        id: ThreadId.make("other-thread"),
        environmentId: otherEnvironmentId,
        pinnedAt: "2026-09-02T00:00:00.000Z",
        createdAt: "2026-09-02T00:00:00.000Z",
      }),
    ];

    expect(await useThreadListActions().moveThread(moved, "up")).toBe(false);
    expect(state.requests).toEqual([]);
  });

  it("moves a keyed thread past a read-only neighbor without writing that neighbor", async () => {
    const moved = makeThread({ pinnedAt: "2026-09-02T00:00:00.000Z", pinOrderKey: "m" });
    state.shells = [
      moved,
      makeThread({
        id: ThreadId.make("other-thread"),
        environmentId: otherEnvironmentId,
        pinnedAt: "2026-09-02T00:00:00.000Z",
        pinOrderKey: "g",
      }),
    ];

    expect(await useThreadListActions().moveThread(moved, "up")).toBe(true);
    expect(state.requests).toEqual([
      expect.objectContaining({ action: "reorderPin", environmentId: primaryEnvironmentId }),
    ]);
  });

  it("rechecks permission between materialization writes", async () => {
    const moved = makeThread({ pinnedAt: "2026-09-02T00:00:00.000Z" });
    state.shells = [
      moved,
      makeThread({
        id: ThreadId.make("other-thread"),
        pinnedAt: "2026-09-02T00:00:00.000Z",
        createdAt: "2026-09-02T00:00:00.000Z",
      }),
    ];
    state.afterRequest = () => state.scopes.get(primaryEnvironmentId)!.clear();

    expect(await useThreadListActions().moveThread(moved, "up")).toBe(false);
    expect(state.requests).toHaveLength(1);
  });
});

describe("moving threads with hidden GOAT Bot threads", () => {
  const pinned = (id: string, pinOrderKey: string) =>
    makeThread({ id: ThreadId.make(id), pinnedAt: "2026-09-02T00:00:00.000Z", pinOrderKey });
  const SESSION = "goat-bot-session:conversation";
  const hide = (...ids: string[]) => {
    state.hiddenBotThreadKeys = new Set(ids.map((id) => `${primaryEnvironmentId}:${id}`));
  };

  it("moves past the next shown thread and leaves the hidden one between them unwritten", async () => {
    const moved = pinned("moved", "m");
    state.shells = [pinned("shown", "c"), pinned(SESSION, "g"), moved];
    hide(SESSION);

    expect(await useThreadListActions().moveThread(moved, "up")).toBe(true);

    expect(state.requests).toHaveLength(1);
    expect(state.requests[0]).toMatchObject({ action: "reorderPin", input: { threadId: "moved" } });
    expect(state.requests[0]!.input.orderKey! < "c").toBe(true);
  });

  it.each([
    ["up", "up"],
    ["to Active", { targetId: null, section: "active", placement: "before" }],
    ["to Pinned", { targetId: null, section: "pinned", placement: "before" }],
  ] as const)("does not reorder a hidden thread reached through search (%s)", async (_, to) => {
    const session = pinned(SESSION, "g");
    state.shells = [pinned("shown", "c"), session];
    hide(SESSION);

    expect(await useThreadListActions().moveThread(session, to)).toBe(false);
    expect(state.requests).toEqual([]);
  });

  it("still settles a hidden thread dropped on Settled", async () => {
    const session = pinned(SESSION, "g");
    state.shells = [pinned("shown", "c"), session];
    hide(SESSION);

    const settled = await useThreadListActions().moveThread(session, {
      targetId: null,
      section: "settled",
      placement: "before",
    });

    expect(settled).toBe(true);
    expect(state.requests.map((request) => request.action)).toEqual(["settle"]);
  });
});

describe("thread reorder connection availability", () => {
  const offlineNeighborCase = (pinnedAt: string | null) => {
    const moved = makeThread({ pinnedAt });
    state.shells = [
      moved,
      makeThread({
        id: ThreadId.make("offline-neighbor"),
        environmentId: otherEnvironmentId,
        createdAt: "2026-09-02T00:00:00.000Z",
        pinnedAt,
      }),
    ];
    state.scopes.get(otherEnvironmentId)?.add(AuthOrchestrationOperateScope);
    state.connectedEnvironmentIds = [primaryEnvironmentId];
    return moved;
  };

  it("rejects pinned materialization involving a cached capable offline neighbor", async () => {
    const moved = offlineNeighborCase("2026-09-02T00:00:00.000Z");

    const { moveThread } = useThreadListActions();
    expect(await moveThread(moved, "up")).toBe(false);
    expect(state.requests).toEqual([]);

    state.connectedEnvironmentIds = [primaryEnvironmentId, otherEnvironmentId];

    expect(await moveThread(moved, "up")).toBe(true);
    expect(state.requests).toHaveLength(2);
    expect(new Set(state.requests.map(({ environmentId }) => environmentId))).toEqual(
      new Set([primaryEnvironmentId, otherEnvironmentId]),
    );
  });

  it("moves an active thread past a cached offline neighbor by writing only itself", async () => {
    const moved = offlineNeighborCase(null);

    expect(await useThreadListActions().moveThread(moved, "up")).toBe(true);
    expect(state.requests).toEqual([
      expect.objectContaining({ action: "reorderActive", environmentId: primaryEnvironmentId }),
    ]);
  });

  it.each(["active", "pinned"] as const)(
    "uses the latest connection state in a retained %s move callback",
    async (section) => {
      const moved = makeThread({
        pinnedAt: section === "pinned" ? "2026-09-02T00:00:00.000Z" : null,
        pinOrderKey: section === "pinned" ? "m" : null,
        activeOrderKey: section === "active" ? "m" : null,
      });
      state.shells = [
        moved,
        makeThread({
          id: ThreadId.make("offline-neighbor"),
          environmentId: otherEnvironmentId,
          pinnedAt: moved.pinnedAt,
          pinOrderKey: section === "pinned" ? "g" : null,
          activeOrderKey: section === "active" ? "g" : null,
        }),
      ];
      const { moveThread } = useThreadListActions();
      state.connectedEnvironmentIds = [];

      expect(await moveThread(moved, "up")).toBe(false);
      expect(state.requests).toEqual([]);

      state.connectedEnvironmentIds = [primaryEnvironmentId];

      expect(await moveThread(moved, "up")).toBe(true);
      expect(state.requests).toEqual([
        expect.objectContaining({
          action: section === "pinned" ? "reorderPin" : "reorderActive",
          environmentId: primaryEnvironmentId,
        }),
      ]);
    },
  );
});

describe("thread action undo", () => {
  it.each([
    ["settleThread", "settle", "Settled", "unsettle"],
    ["snoozeThread", "snooze", "Snoozed", "unsnooze"],
  ] as const)(
    "%s keeps the successful request's undo when a duplicate is rejected",
    async (handler, action, notice, inverse) => {
      const actions = useThreadListActions();
      const thread = makeThread();
      const first = actions[handler](thread, "2099-01-01T09:00:00.000Z");

      expect(await actions[handler](thread, "2099-01-01T09:00:00.000Z")).toBe(false);
      expect(await first).toBe(true);
      expect(state.requests.map(({ action }) => action)).toEqual([action]);
      expect(readThreadUndoNotice()?.action).toBe(notice);
      await readThreadUndoNotice()!.undo();
      expect(state.requests.map(({ action }) => action)).toEqual([action, inverse]);
    },
  );

  it("re-snoozes a thread whose queued snooze an offline settle replaced", async () => {
    const snoozedUntil = "2099-01-01T09:00:00.000Z";
    const thread = makeThread({ pinnedAt: "2026-01-01T00:00:00.000Z", snoozedUntil });
    state.shells = [thread];
    await useThreadListActions().settleThread(thread);
    // Cancelling the queued settle also drops the snooze it replaced on the device.
    state.shells = [{ ...thread, snoozedUntil: null }];
    state.unsettleValue = { sequence: 0, cancelledOnDevice: true };
    await readThreadUndoNotice()!.undo();
    expect(state.requests.map(({ action }) => action)).toEqual(["settle", "unsettle", "snooze"]);
    expect(state.requests[2]?.input.snoozedUntil).toBe(snoozedUntil);
  });

  it("keeps the latest unpin undo after concurrent unpin requests", async () => {
    const actions = useThreadListActions();
    const thread = makeThread();
    expect(await Promise.all([actions.unpinThread(thread), actions.unpinThread(thread)])).toEqual([
      true,
      true,
    ]);
    expect(readThreadUndoNotice()?.action).toBe("Unpinned");
    await readThreadUndoNotice()!.undo();
    expect(state.requests.map(({ action }) => action)).toEqual(["unpin", "unpin", "pin"]);
  });

  it("rejects a concurrent archive request without sending another mutation", async () => {
    const actions = useThreadListActions();
    const thread = makeThread();
    const first = actions.archiveThread(thread);
    expect(await actions.archiveThread(thread)).toBe(false);
    expect(await first).toBe(true);
    expect(state.requests.map(({ action }) => action)).toEqual(["archive"]);
    expect(state.archivedRefreshes).toEqual([primaryEnvironmentId]);
  });

  it("sends a different action while one is pending for the same thread", async () => {
    const actions = useThreadListActions();
    const thread = makeThread();
    const settleResponse = Promise.withResolvers<void>();
    state.heldActions.set("settle", settleResponse.promise);

    const pending = [
      actions.settleThread(thread),
      actions.unsettleThread(thread),
      actions.settleThread(thread),
    ];
    settleResponse.resolve();

    expect(await Promise.all(pending)).toEqual([true, true, true]);
    expect(state.requests.map(({ action }) => action)).toEqual(["settle", "unsettle", "settle"]);
  });

  it("restores pin placement and snooze after settling, only once", async () => {
    const thread = makeThread({
      pinnedAt: "2026-09-02T00:00:00.000Z",
      pinOrderKey: "m",
      snoozedUntil: "2099-01-01T09:00:00.000Z",
    });
    expect(await useThreadListActions().settleThread(thread)).toBe(true);
    const undo = readThreadUndoNotice()!.undo;
    expect(readThreadUndoNotice()?.action).toBe("Settled");
    await undo();
    await undo();
    expect(state.requests.map(({ action }) => action)).toEqual([
      "settle",
      "unsettle",
      "pin",
      "snooze",
    ]);
    expect(state.requests[2]?.input).toEqual({ threadId: thread.id, orderKey: "m" });
    expect(state.requests[3]?.input).toEqual({
      threadId: thread.id,
      snoozedUntil: thread.snoozedUntil,
    });
    expect(readThreadUndoNotice()).toBeNull();
  });

  // regression: #21401 restore archive and thread action undo
  it("wakes a snoozed thread through the undo action", async () => {
    const thread = makeThread();
    await useThreadListActions().snoozeThread(thread, "2099-01-01T09:00:00.000Z");
    expect(readThreadUndoNotice()?.action).toBe("Snoozed");
    await readThreadUndoNotice()!.undo();
    expect(state.requests.at(-1)).toMatchObject({
      action: "unsnooze",
      environmentId: thread.environmentId,
      input: { threadId: thread.id, reason: "user" },
    });
  });

  it.each([null, "2099-01-01T09:00:00.000Z", "2000-01-01T09:00:00.000Z"])(
    "restores an unpinned thread's previous position and unexpired snooze (%s)",
    async (snoozedUntil) => {
      const thread = makeThread({
        pinnedAt: "2026-09-02T00:00:00.000Z",
        pinOrderKey: "m",
        snoozedUntil,
      });
      await useThreadListActions().unpinThread(thread);
      expect(readThreadUndoNotice()?.action).toBe("Unpinned");
      await readThreadUndoNotice()!.undo();
      // 2099 is the unexpired case; 2000 has long passed.
      const restoresSnooze = snoozedUntil === "2099-01-01T09:00:00.000Z";
      expect(state.requests.map(({ action }) => action)).toEqual(
        restoresSnooze ? ["unpin", "pin", "snooze"] : ["unpin", "pin"],
      );
      expect(state.requests[1]).toMatchObject({
        action: "pin",
        input: { threadId: thread.id, orderKey: "m" },
      });
      if (restoresSnooze) {
        expect(state.requests[2]).toMatchObject({
          action: "snooze",
          environmentId: thread.environmentId,
          input: { threadId: thread.id, snoozedUntil },
        });
      }
    },
  );

  it.each(["settleThread", "unpinThread"] as const)(
    "%s plans its undo from the live row when the list holds an older one",
    async (handler) => {
      const held = makeThread({ pinnedAt: "2026-09-02T00:00:00.000Z", pinOrderKey: "m" });
      const live = makeThread({
        pinnedAt: "2026-09-02T00:00:00.000Z",
        pinOrderKey: "t",
        snoozedUntil: "2099-01-01T09:00:00.000Z",
      });
      state.shells = [live];
      await useThreadListActions()[handler](held);
      await readThreadUndoNotice()!.undo();
      expect(state.requests.slice(-2)).toMatchObject([
        { action: "pin", input: { threadId: live.id, orderKey: "t" } },
        { action: "snooze", input: { threadId: live.id, snoozedUntil: live.snoozedUntil } },
      ]);
    },
  );

  // regression: #21401 restore archive and thread action undo
  it("does not restore snooze if undoing an unpin fails", async () => {
    const thread = makeThread({
      pinnedAt: "2026-09-02T00:00:00.000Z",
      snoozedUntil: "2099-01-01T09:00:00.000Z",
    });
    await useThreadListActions().unpinThread(thread);
    state.failedAction = "pin";
    await readThreadUndoNotice()!.undo();
    expect(state.requests.map(({ action }) => action)).toEqual(["unpin", "pin"]);
  });

  it("invalidates a retained undo when another hook pins the thread", async () => {
    const thread = makeThread();
    await useThreadListActions().unpinThread(thread);
    const undo = readThreadUndoNotice()!.undo;
    await useThreadListActions().pinThread(thread);
    await undo();
    expect(state.requests.map(({ action }) => action)).toEqual(["unpin", "pin"]);
    expect(readThreadUndoNotice()).toBeNull();
  });

  // regression: #21401 restore archive and thread action undo
  it("does not offer undo for a failed action", async () => {
    state.failedAction = "settle";
    expect(await useThreadListActions().settleThread(makeThread())).toBe(false);
    expect(readThreadUndoNotice()).toBeNull();
  });

  it("stops restoring after a failed inverse command", async () => {
    const thread = makeThread({
      pinnedAt: "2026-09-02T00:00:00.000Z",
      snoozedUntil: "2099-01-01T09:00:00.000Z",
    });
    await useThreadListActions().settleThread(thread);
    state.failedAction = "unsettle";
    await readThreadUndoNotice()!.undo();
    expect(state.requests.map(({ action }) => action)).toEqual(["settle", "unsettle"]);
    expect(state.alerts.at(-1)?.title).toBe("Could not un-settle thread");
  });

  it("rechecks the destination permission before undoing", async () => {
    await useThreadListActions().unpinThread(makeThread());
    state.scopes.get(primaryEnvironmentId)!.clear();
    await readThreadUndoNotice()!.undo();
    expect(state.requests.map(({ action }) => action)).toEqual(["unpin"]);
  });

  // regression: #21401 restore archive and thread action undo
  it("expires undo after five seconds", async () => {
    vi.useFakeTimers();
    await useThreadListActions().unpinThread(makeThread());
    const undo = readThreadUndoNotice()!.undo;
    vi.advanceTimersByTime(5_000);
    expect(readThreadUndoNotice()).toBeNull();
    await undo();
    expect(state.requests.map(({ action }) => action)).toEqual(["unpin"]);
  });

  it("keeps the earlier Undo until archiving succeeds", async () => {
    const actions = useThreadListActions();
    const thread = makeThread();
    await actions.settleThread(thread);
    state.failedAction = "archive";
    expect(await actions.archiveThread(thread)).toBe(false);
    expect(readThreadUndoNotice()?.action).toBe("Settled");

    state.failedAction = null;
    expect(await actions.archiveThread(thread)).toBe(true);
    expect(readThreadUndoNotice()).toBeNull();
  });
});

describe("thread archive guard", () => {
  it("keeps active provider runs out of the archive", async () => {
    const thread = makeThread({
      runtime: {
        status: "running",
        activeRunId: RunId.make("active-run"),
        providerInstanceId: ProviderInstanceId.make("codex"),
        providerName: "codex",
        lastError: null,
        updatedAt: "2026-09-02T00:00:00.000Z",
      },
    });
    expect(await useThreadListActions().archiveThread(thread)).toBe(false);
    expect(state.requests).toEqual([]);
    expect(state.archivedRefreshes).toEqual([]);
    expect(state.alerts.at(-1)?.title).toBe("Could not archive thread");
  });

  it("guards the live row when the list holds one from before the run started", async () => {
    state.shells = [
      makeThread({
        runtime: {
          status: "running",
          activeRunId: RunId.make("active-run"),
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: "codex",
          lastError: null,
          updatedAt: "2026-09-02T00:00:00.000Z",
        },
      }),
    ];
    expect(await useThreadListActions().archiveThread(makeThread())).toBe(false);
    expect(state.requests).toEqual([]);
  });
});
