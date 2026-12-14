import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { clearRemoteSideChatForkCapability, setRemoteSideChatForkCapability } from "@goat2/client/remote-capabilities";
import { CommandId, OrchestrationV2DispatchCommandError } from "@goat2/contracts";

const parentModel = {
  instanceId: "local",
  model: "standard",
  options: [{ id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value: true }],
};

const test = vi.hoisted(() => ({
  shells: [] as unknown[],
  allowed: true,
  fork: vi.fn(),
  create: vi.fn(),
  start: vi.fn(),
  open: vi.fn(),
  alert: vi.fn(),
  clear: vi.fn(),
  listeners: new Set<(threads: never[]) => void>(),
  shellStates: new Map<string, unknown>(),
  shellListeners: new Map<string, Set<(state: never) => void>>(),
  draft: { text: "/btw question", attachments: [], context: undefined },
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => test.shells }));
vi.mock("../../components/ui/Dialog", () => ({ alert: test.alert }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "new-id" }));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => test.allowed }));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {
    subscribe: (atom: unknown, listener: (threads: never[]) => void) => {
      if (typeof atom === "string") {
        const listeners = test.shellListeners.get(atom) ?? new Set();
        listeners.add(listener);
        test.shellListeners.set(atom, listeners);
        return () => listeners.delete(listener);
      }
      test.listeners.add(listener);
      return () => test.listeners.delete(listener);
    },
    get: (atom: unknown) =>
      typeof atom === "string"
        ? (test.shellStates.get(atom) ?? {
            generation: 0,
            snapshot: { _tag: "None" },
            removedAt: new Map(),
          })
        : test.shells,
  },
}));
vi.mock("../../state/shell", () => ({ environmentShell: { stateValueAtom: (id: string) => id } }));
vi.mock("../../state/threads", () => ({
  environmentThreadShells: { threadShellsAtom: {} },
  threadEnvironment: { forkAsSideChat: "fork", create: "create", startTurn: "start" },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (name: "fork" | "create" | "start") => test[name],
}));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerDraftSnapshot: () => test.draft,
  clearComposerDraftContent: test.clear,
}));
vi.mock("./useOpenLinkedThread", () => ({ useOpenLinkedThread: () => test.open }));

import { useSideChatCommand } from "./useSideChatCommand";

it("refuses a side chat on a remote thread before creating anything locally", async () => {
  test.allowed = true;
  test.fork
    .mockReset()
    .mockResolvedValue(AsyncResult.failure(Cause.fail(new Error("unsupported"))));
  test.create
    .mockReset()
    .mockResolvedValue({ _tag: "Success", value: { sequence: 10, threadId: "host-side" } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  test.alert.mockReset();
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  await act(async () => {
    await send?.({
      thread: {
        id: "goat2-remote:studio:thread",
        environmentId: "env",
        title: "Parent",
        source: { remoteMachine: { nodeId: "studio", name: "Studio Mac" } },
        latestRun: {},
        lineage: { relationshipToParent: "fork" },
        sideChatOf: null,
      } as never,
      threadKey: "env:remote",
      text: "/side question",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).not.toHaveBeenCalled();
  expect(test.create).not.toHaveBeenCalled();
  expect(test.start).not.toHaveBeenCalled();
  expect(test.alert).toHaveBeenCalledWith(
    "Side chat unavailable",
    "Manage this thread on Studio Mac.",
  );
  await act(async () => root.unmount());
});

it.each([false, true])("sends and opens the host-created side chat (fork attempted: %s)", async (hasRun) => {
  test.shells = [];
  test.allowed = true;
  test.fork.mockReset().mockResolvedValue(AsyncResult.failure(Cause.fail(new Error("unsupported"))));
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10, threadId: "host-side" } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  test.open.mockReset();
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => { send = command; }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  await act(async () => {
    await send?.({
      thread: { id: "host-parent", environmentId: `host-env-${hasRun}`, projectId: "project", title: "Parent",
        modelSelection: parentModel, latestRun: hasRun ? {} : null, runtimeMode: "full-access", lineage: { relationshipToParent: "fork" }, sideChatOf: null } as never,
      threadKey: `host-env-${hasRun}:host-parent`, text: "/side question", connected: true, hasAttachmentsOrContext: false,
    });
  });
  expect(test.create).toHaveBeenCalledWith(expect.objectContaining({ input: expect.objectContaining({
    threadId: "new-id", sideChatOf: "host-parent",
    modelSelection: { instanceId: "local", model: "standard", options: [{ id: "reasoningEffort", value: "high" }] },
  }) }));
  expect(test.start).toHaveBeenCalledWith(expect.objectContaining({ input: expect.objectContaining({
    threadId: "host-side", message: expect.objectContaining({ text: "question" }),
  }) }));
  expect(test.fork).toHaveBeenCalledTimes(hasRun ? 1 : 0);
  expect(test.open).toHaveBeenCalledWith({ environmentId: `host-env-${hasRun}`, threadId: "host-side" });
  await act(async () => root.unmount());
});

it("creates and opens a scoped side chat, preserving a draft edited during delivery", async () => {
  test.shells = [];
  test.allowed = true;
  test.fork.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.start.mockReset().mockImplementation(async () => {
    test.draft.text = "newer draft";
    return { _tag: "Success" };
  });
  test.open.mockReset();
  test.clear.mockReset();
  test.draft = { text: "/btw question", attachments: [], context: undefined };
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const thread = {
    id: "parent",
    environmentId: "env",
    projectId: "project",
    title: "Task",
    latestRun: {},
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
  } as never;
  await act(async () => {
    await send?.({
      thread,
      threadKey: "env:parent",
      text: "/btw question",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).toHaveBeenCalledWith(
    expect.objectContaining({
      environmentId: "env",
      input: expect.objectContaining({ sourceThreadId: "parent", targetThreadId: "new-id" }),
    }),
  );
  expect(test.start).toHaveBeenCalledWith(
    expect.objectContaining({
      environmentId: "env",
      input: expect.objectContaining({
        threadId: "new-id",
        runtimeMode: "approval-required",
        message: expect.objectContaining({ text: "question" }),
      }),
    }),
  );
  expect(test.clear).not.toHaveBeenCalled();
  expect(test.open).toHaveBeenCalledWith({ environmentId: "env", threadId: "new-id" });
  await act(async () => root.unmount());
});

it("does not create or send when the environment scope is missing", async () => {
  test.allowed = false;
  test.fork.mockReset();
  test.create.mockReset();
  test.start.mockReset();
  test.alert.mockReset();
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  await act(async () => {
    await send?.({
      thread: { environmentId: "env" } as never,
      threadKey: "env:parent",
      text: "/side hello",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).not.toHaveBeenCalled();
  expect(test.create).not.toHaveBeenCalled();
  expect(test.start).not.toHaveBeenCalled();
  expect(test.alert).toHaveBeenCalled();
  await act(async () => root.unmount());
});

it("reuses an existing side chat and keeps the draft when sending fails", async () => {
  test.allowed = true;
  test.shells = [
    {
      id: "existing",
      environmentId: "env",
      sideChatOf: "parent",
      archivedAt: null,
      deletedAt: null,
      createdAt: "2026-01-01",
    },
  ];
  test.fork.mockReset();
  test.create.mockReset();
  test.start.mockReset().mockResolvedValue(AsyncResult.failure(Cause.fail(new Error("offline"))));
  test.open.mockReset();
  test.clear.mockReset();
  test.alert.mockReset();
  test.draft = { text: "/side question", attachments: [], context: undefined };
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const thread = {
    id: "parent",
    environmentId: "env",
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
  } as never;
  await act(async () => {
    await send?.({
      thread,
      threadKey: "env:parent",
      text: "/side question",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).not.toHaveBeenCalled();
  expect(test.create).not.toHaveBeenCalled();
  expect(test.start).toHaveBeenCalledWith(
    expect.objectContaining({ input: expect.objectContaining({ threadId: "existing" }) }),
  );
  expect(test.clear).not.toHaveBeenCalled();
  expect(test.open).toHaveBeenCalledWith({ environmentId: "env", threadId: "existing" });
  await act(async () => root.unmount());
});

it("reuses a newly created side chat before its shell reaches this device", async () => {
  test.allowed = true;
  test.shells = [];
  test.fork.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  test.open.mockReset();
  test.clear.mockReset();
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const thread = {
    id: "parent-race",
    environmentId: "env-race",
    projectId: "project",
    title: "Task",
    latestRun: {},
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
  } as never;
  await act(async () => {
    await send?.({
      thread,
      threadKey: "env-race:parent-race",
      text: "/side one",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  await act(async () => root.unmount());
  const reopened = createRoot(document.createElement("div"));
  await act(async () => reopened.render(<Harness />));
  await act(async () => {
    await send?.({
      thread,
      threadKey: "env-race:parent-race",
      text: "/side two",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).toHaveBeenCalledTimes(1);
  expect(test.create).not.toHaveBeenCalled();
  expect(test.start).toHaveBeenCalledTimes(2);
  expect(test.start).toHaveBeenNthCalledWith(
    2,
    expect.objectContaining({
      environmentId: "env-race",
      input: expect.objectContaining({
        threadId: "new-id",
        message: expect.objectContaining({ text: "two" }),
      }),
    }),
  );
  test.shells = [
    {
      id: "new-id",
      environmentId: "env-race",
      sideChatOf: "parent-race",
      archivedAt: null,
      deletedAt: null,
      createdAt: "2026-01-01",
    },
  ];
  for (const listener of test.listeners) listener(test.shells as never[]);
  test.shells = [];
  await act(async () => {
    await send?.({
      thread,
      threadKey: "env-race:parent-race",
      text: "/side three",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).toHaveBeenCalledTimes(2);
  await act(async () => reopened.unmount());
});

it("does not reuse a pending side chat from another environment", async () => {
  test.allowed = true;
  test.shells = [];
  test.fork.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const source = {
    id: "same-parent",
    projectId: "project",
    title: "Task",
    latestRun: {},
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
  };
  await act(async () => {
    await send?.({
      thread: { ...source, environmentId: "scope-one" } as never,
      threadKey: "scope-one:same-parent",
      text: "/side one",
      connected: true,
      hasAttachmentsOrContext: false,
    });
    await send?.({
      thread: { ...source, environmentId: "scope-two" } as never,
      threadKey: "scope-two:same-parent",
      text: "/side two",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).toHaveBeenCalledTimes(2);
  expect(test.fork).toHaveBeenNthCalledWith(
    2,
    expect.objectContaining({ environmentId: "scope-two" }),
  );
  await act(async () => root.unmount());
});

it("does not start two forks for the same parent from separate mounted views", async () => {
  test.allowed = true;
  test.shells = [];
  test.alert.mockReset();
  const forkResult = Promise.withResolvers<{ _tag: "Success"; value: { sequence: number } }>();
  test.fork.mockReset().mockReturnValue(forkResult.promise);
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  let first: ReturnType<typeof useSideChatCommand> | undefined;
  let second: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const firstCommand = useSideChatCommand();
    const secondCommand = useSideChatCommand();
    useLayoutEffect(() => {
      first = firstCommand;
      second = secondCommand;
    }, [firstCommand, secondCommand]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const thread = {
    id: "concurrent-parent",
    environmentId: "concurrent-env",
    projectId: "project",
    title: "Task",
    latestRun: {},
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
  } as never;
  const input = {
    thread,
    threadKey: "concurrent-env:concurrent-parent",
    text: "/side question",
    connected: true,
    hasAttachmentsOrContext: false,
  };
  let pending: Promise<boolean> | undefined;
  await act(async () => {
    pending = first?.(input);
    await second?.(input);
  });
  expect(test.fork).toHaveBeenCalledTimes(1);
  expect(test.alert).toHaveBeenCalled();
  await act(async () => {
    forkResult.resolve({ _tag: "Success", value: { sequence: 10 } });
    await pending;
  });
  expect(test.start).toHaveBeenCalledTimes(1);
  await act(async () => root.unmount());
});

it("forgets a side chat deleted before the next authoritative shell snapshot", async () => {
  test.allowed = true;
  test.shells = [];
  test.fork
    .mockReset()
    .mockResolvedValueOnce({ _tag: "Success", value: { sequence: 10 } })
    .mockResolvedValueOnce({ _tag: "Success", value: { sequence: 12 } })
    .mockResolvedValue({ _tag: "Success", value: { sequence: 14 } });
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  test.shellStates.set("deleted-env", {
    generation: 1,
    snapshot: { _tag: "Some", value: { snapshotSequence: 8, threads: [] } },
    removedAt: new Map(),
  });
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const thread = {
    id: "deleted-parent",
    environmentId: "deleted-env",
    projectId: "project",
    title: "Task",
    latestRun: {},
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
  } as never;
  const input = {
    thread,
    threadKey: "deleted-env:deleted-parent",
    text: "/side question",
    connected: true,
    hasAttachmentsOrContext: false,
  };
  await act(async () => {
    await send?.(input);
  });
  const stale = {
    generation: 2,
    snapshot: { _tag: "Some", value: { snapshotSequence: 9, threads: [] } },
    removedAt: new Map(),
  };
  test.shellStates.set("deleted-env", stale);
  for (const listener of test.shellListeners.get("deleted-env") ?? []) listener(stale as never);
  await act(async () => {
    await send?.(input);
  });
  expect(test.fork).toHaveBeenCalledTimes(1);
  const laterDelta = {
    ...stale,
    snapshot: { _tag: "Some", value: { snapshotSequence: 11, threads: [] } },
  };
  test.shellStates.set("deleted-env", laterDelta);
  for (const listener of test.shellListeners.get("deleted-env") ?? [])
    listener(laterDelta as never);
  await act(async () => {
    await send?.(input);
  });
  expect(test.fork).toHaveBeenCalledTimes(1);
  const afterDeletion = {
    generation: 3,
    snapshot: { _tag: "Some", value: { snapshotSequence: 11, threads: [] } },
    removedAt: new Map(),
  };
  test.shellStates.set("deleted-env", afterDeletion);
  for (const listener of test.shellListeners.get("deleted-env") ?? [])
    listener(afterDeletion as never);
  expect(test.shellListeners.get("deleted-env")?.size).toBe(0);
  await act(async () => {
    await send?.(input);
  });
  expect(test.fork).toHaveBeenCalledTimes(2);
  const oldRemoval = { ...afterDeletion, removedAt: new Map([["new-id", 9]]) };
  test.shellStates.set("deleted-env", oldRemoval);
  for (const listener of test.shellListeners.get("deleted-env") ?? [])
    listener(oldRemoval as never);
  await act(async () => {
    await send?.(input);
  });
  expect(test.fork).toHaveBeenCalledTimes(2);
  const removal = { ...afterDeletion, removedAt: new Map([["new-id", 13]]) };
  test.shellStates.set("deleted-env", removal);
  for (const listener of test.shellListeners.get("deleted-env") ?? []) listener(removal as never);
  await act(async () => {
    await send?.(input);
  });
  expect(test.fork).toHaveBeenCalledTimes(3);
  await act(async () => root.unmount());
});

it("expires an unforked side chat after a later removal", async () => {
  test.allowed = true;
  test.shells = [];
  test.fork.mockReset();
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 20 } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  test.shellStates.set("empty-env", {
    generation: 1,
    snapshot: { _tag: "Some", value: { snapshotSequence: 19, threads: [] } },
    removedAt: new Map(),
  });
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const thread = {
    id: "empty-parent",
    modelSelection: parentModel,
    environmentId: "empty-env",
    projectId: "project",
    title: "Task",
    latestRun: null,
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
  } as never;
  const input = {
    thread,
    threadKey: "empty-env:empty-parent",
    text: "/side question",
    connected: true,
    hasAttachmentsOrContext: false,
  };
  await act(async () => {
    await send?.(input);
  });
  const removed = {
    generation: 1,
    snapshot: { _tag: "Some", value: { snapshotSequence: 21, threads: [] } },
    removedAt: new Map([["new-id", 21]]),
  };
  test.shellStates.set("empty-env", removed);
  for (const listener of test.shellListeners.get("empty-env") ?? []) listener(removed as never);
  await act(async () => {
    await send?.(input);
  });
  expect(test.fork).not.toHaveBeenCalled();
  expect(test.create).toHaveBeenCalledTimes(2);
  await act(async () => root.unmount());
});

it.each([false, true])(
  "reconciles a snapshot received before registration (target present: %s)",
  async (present) => {
    test.allowed = true;
    test.shells = [];
    const environmentId = `early-snapshot-${present}`;
    test.shellStates.set(environmentId, {
      generation: 1,
      snapshot: { _tag: "Some", value: { snapshotSequence: 8, threads: [] } },
      removedAt: new Map(),
    });
    test.fork.mockReset().mockImplementation(async () => {
      test.shellStates.set(environmentId, {
        generation: 2,
        snapshot: {
          _tag: "Some",
          value: { snapshotSequence: 11, threads: present ? [{ id: "new-id" }] : [] },
        },
        removedAt: new Map(),
      });
      return { _tag: "Success", value: { sequence: 10 } };
    });
    test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
    test.start.mockReset().mockResolvedValue({ _tag: "Success" });
    let send: ReturnType<typeof useSideChatCommand> | undefined;
    function Harness() {
      const command = useSideChatCommand();
      useLayoutEffect(() => {
        send = command;
      }, [command]);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    const thread = {
      id: "early-parent",
      environmentId,
      projectId: "project",
      title: "Task",
      latestRun: {},
      runtimeMode: "approval-required",
      lineage: { relationshipToParent: "fork" },
      sideChatOf: null,
    } as never;
    const input = {
      thread,
      threadKey: `${environmentId}:early-parent`,
      text: "/side question",
      connected: true,
      hasAttachmentsOrContext: false,
    };
    await act(async () => {
      await send?.(input);
    });
    await act(async () => {
      await send?.(input);
    });
    expect(test.fork).toHaveBeenCalledTimes(present ? 1 : 2);
    expect(test.shellListeners.get(environmentId)?.size ?? 0).toBe(present ? 1 : 0);
    await act(async () => root.unmount());
  },
);

it("opens a side chat while the parent approval stays pending", async () => {
  test.shells = [];
  test.allowed = true;
  test.fork.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.create.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 10 } });
  test.start.mockReset().mockResolvedValue({ _tag: "Success" });
  test.open.mockReset();
  test.draft = { text: "/side question", attachments: [], context: undefined };
  let send: ReturnType<typeof useSideChatCommand> | undefined;
  function Harness() {
    const command = useSideChatCommand();
    useLayoutEffect(() => {
      send = command;
    }, [command]);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
  const parent = {
    id: "approval-parent",
    environmentId: "env",
    projectId: "project",
    title: "Task",
    latestRun: {},
    runtimeMode: "approval-required",
    lineage: { relationshipToParent: "fork" },
    sideChatOf: null,
    hasPendingApprovals: true,
  } as never;
  await act(async () => {
    await send?.({
      thread: parent,
      threadKey: "env:approval-parent",
      text: "/side question",
      connected: true,
      hasAttachmentsOrContext: false,
    });
  });
  expect(test.fork).toHaveBeenCalledOnce();
  expect(test.start).toHaveBeenCalledWith(
    expect.objectContaining({
      input: expect.objectContaining({ message: expect.objectContaining({ text: "question" }) }),
    }),
  );
  expect(test.open).toHaveBeenCalledWith({ environmentId: "env", threadId: "new-id" });
  expect((parent as { hasPendingApprovals: boolean }).hasPendingApprovals).toBe(true);
  await act(async () => root.unmount());
});

it("starts and opens a remote side chat when host_status.remoteSideChatFork is true, skipping fork", async () => {
  const envId = "remote-side-env-ok";
  const owner = {};
  setRemoteSideChatForkCapability(envId, owner, true);
  try {
    test.shells = [];
    test.allowed = true;
    test.fork.mockReset();
    test.create
      .mockReset()
      .mockResolvedValue({ _tag: "Success", value: { sequence: 1, threadId: "goat2-remote:studio:side-1" } });
    test.start.mockReset().mockResolvedValue({ _tag: "Success" });
    test.open.mockReset();
    test.alert.mockReset();
    let send: ReturnType<typeof useSideChatCommand> | undefined;
    function Harness() {
      const command = useSideChatCommand();
      useLayoutEffect(() => {
        send = command;
      }, [command]);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    await act(async () => {
      await send?.({
        thread: {
          id: "goat2-remote:studio:parent-1",
          modelSelection: parentModel,
          environmentId: envId,
          projectId: "goat2-folder:remote:studio:/repo",
          title: "Remote Parent",
          source: { remoteMachine: { nodeId: "studio", name: "Studio Mac" } },
          latestRun: {},
          runtimeMode: "full-access",
          lineage: { relationshipToParent: null },
          sideChatOf: null,
        } as never,
        threadKey: `${envId}:goat2-remote:studio:parent-1`,
        text: "/side remote question",
        connected: true,
        hasAttachmentsOrContext: false,
      });
    });
    expect(test.fork).not.toHaveBeenCalled();
    expect(test.create).toHaveBeenCalledTimes(1);
    expect(test.create).toHaveBeenCalledWith(
      expect.objectContaining({
        environmentId: envId,
        input: expect.objectContaining({ sideChatOf: "goat2-remote:studio:parent-1" }),
      }),
    );
    expect(test.start).toHaveBeenCalledWith(
      expect.objectContaining({
        environmentId: envId,
        input: expect.objectContaining({
          threadId: "goat2-remote:studio:side-1",
          message: expect.objectContaining({ text: "remote question" }),
        }),
      }),
    );
    expect(test.open).toHaveBeenCalledWith({
      environmentId: envId,
      threadId: "goat2-remote:studio:side-1",
    });
    expect(test.alert).not.toHaveBeenCalled();
    await act(async () => root.unmount());
  } finally {
    clearRemoteSideChatForkCapability(envId, owner);
  }
});

it("reuses a delayed remote pending side chat across higher shell snapshotSequence and coexisting local pending side chats without creating duplicates", async () => {
  const envId = "remote-side-env-delayed";
  const owner = {};
  setRemoteSideChatForkCapability(envId, owner, true);
  try {
    test.shells = [];
    test.allowed = true;
    test.shellStates.set(envId, {
      generation: 5,
      snapshot: { _tag: "Some", value: { snapshotSequence: 500, threads: [] } },
      removedAt: new Map(),
    });
    test.fork.mockReset().mockResolvedValue({ _tag: "Success", value: { sequence: 1 } });
    test.create
      .mockReset()
      .mockResolvedValueOnce({ _tag: "Success", value: { sequence: 2, threadId: "goat2-remote:studio:side-delayed" } })
      .mockResolvedValueOnce({ _tag: "Success", value: { sequence: 3, threadId: "goat2-remote:studio:side-dup" } });
    test.start.mockReset().mockResolvedValue({ _tag: "Success" });
    test.open.mockReset();
    let send: ReturnType<typeof useSideChatCommand> | undefined;
    function Harness() {
      const command = useSideChatCommand();
      useLayoutEffect(() => {
        send = command;
      }, [command]);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    const localParent = {
      id: "local-sibling",
      modelSelection: parentModel,
      environmentId: envId,
      projectId: "project",
      title: "Local Parent",
      latestRun: {},
      runtimeMode: "full-access",
      lineage: { relationshipToParent: null },
      sideChatOf: null,
    } as never;
    const remoteParent = {
      id: "goat2-remote:studio:parent-delayed",
      modelSelection: parentModel,
      environmentId: envId,
      projectId: "goat2-folder:remote:studio:/repo",
      title: "Remote Parent",
      source: { remoteMachine: { nodeId: "studio", name: "Studio Mac" } },
      latestRun: {},
      runtimeMode: "full-access",
      lineage: { relationshipToParent: null },
      sideChatOf: null,
    } as never;

    // 1. Start a remote side chat while shell snapshotSequence (500) >> command localSequence (2).
    await act(async () => {
      await send?.({
        thread: remoteParent,
        threadKey: `${envId}:goat2-remote:studio:parent-delayed`,
        text: "/side first",
        connected: true,
        hasAttachmentsOrContext: false,
      });
    });
    // 2. Also start a local sibling in the same environment so environmentWatchers is active.
    test.shellStates.set(envId, {
      generation: 5,
      snapshot: { _tag: "Some", value: { snapshotSequence: 0, threads: [] } },
      removedAt: new Map(),
    });
    await act(async () => {
      await send?.({
        thread: localParent,
        threadKey: `${envId}:local-sibling`,
        text: "/side local",
        connected: true,
        hasAttachmentsOrContext: false,
      });
    });
    // 3. A newer shell snapshot arrives (generation 6, snapshotSequence 600) BEFORE the remote card arrives.
    const nextSnapshot = {
      generation: 6,
      snapshot: { _tag: "Some", value: { snapshotSequence: 600, threads: [] } },
      removedAt: new Map(),
    };
    test.shellStates.set(envId, nextSnapshot);
    for (const listener of test.shellListeners.get(envId) ?? []) listener(nextSnapshot as never);

    // 4. Repeat /side on the remote thread before its card arrives: MUST reuse side-delayed, NOT create a duplicate!
    await act(async () => {
      await send?.({
        thread: remoteParent,
        threadKey: `${envId}:goat2-remote:studio:parent-delayed`,
        text: "/side second",
        connected: true,
        hasAttachmentsOrContext: false,
      });
    });
    expect(test.create).toHaveBeenCalledTimes(1);
    expect(test.start).toHaveBeenLastCalledWith(
      expect.objectContaining({
        input: expect.objectContaining({
          threadId: "goat2-remote:studio:side-delayed",
          message: expect.objectContaining({ text: "second" }),
        }),
      }),
    );

    // 5. Once the scoped remote card arrives, pending reconciles cleanly.
    test.shells = [
      {
        id: "goat2-remote:studio:side-delayed",
        environmentId: envId,
        sideChatOf: "goat2-remote:studio:parent-delayed",
        archivedAt: null,
        deletedAt: null,
        createdAt: "2026-12-09T00:00:00Z",
      },
    ];
    for (const listener of test.listeners) listener(test.shells as never[]);
    await act(async () => root.unmount());
  } finally {
    clearRemoteSideChatForkCapability(envId, owner);
  }
});

it("retains unobserved pending remote side chat on transient/disconnect/unknown_outcome/interrupted failures and clears ONLY on authoritative thread_not_found for that exact target", async () => {
  const envId = "remote-side-env-errors";
  const owner = {};
  setRemoteSideChatForkCapability(envId, owner, true);
  try {
    test.shells = [];
    test.allowed = true;
    test.fork.mockReset();
    test.create
      .mockReset()
      .mockResolvedValueOnce({ _tag: "Success", value: { sequence: 1, threadId: "goat2-remote:studio:side-a" } })
      .mockResolvedValueOnce({ _tag: "Success", value: { sequence: 2, threadId: "goat2-remote:studio:side-b" } });
    test.start.mockReset();
    test.open.mockReset();
    test.alert.mockReset();
    let send: ReturnType<typeof useSideChatCommand> | undefined;
    function Harness() {
      const command = useSideChatCommand();
      useLayoutEffect(() => {
        send = command;
      }, [command]);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    const remoteParent = {
      id: "goat2-remote:studio:parent-err",
      modelSelection: parentModel,
      environmentId: envId,
      projectId: "goat2-folder:remote:studio:/repo",
      title: "Remote Parent",
      source: { remoteMachine: { nodeId: "studio", name: "Studio Mac" } },
      latestRun: {},
      runtimeMode: "full-access",
      lineage: { relationshipToParent: null },
      sideChatOf: null,
    } as never;
    const sendRemote = (text: string) =>
      send?.({
        thread: remoteParent,
        threadKey: `${envId}:goat2-remote:studio:parent-err`,
        text,
        connected: true,
        hasAttachmentsOrContext: false,
      });

    // Initial create succeeds; first send fails with transient offline error -> retain pending.
    test.start.mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("offline"))));
    await act(async () => {
      await sendRemote("/side one");
    });
    expect(test.create).toHaveBeenCalledTimes(1);
    expect(test.open).toHaveBeenLastCalledWith({
      environmentId: envId,
      threadId: "goat2-remote:studio:side-a",
    });

    // Second send fails with unknown_outcome -> retain pending (still no second create).
    test.start.mockResolvedValueOnce(
      AsyncResult.failure(
        Cause.fail(
          new OrchestrationV2DispatchCommandError({
            commandId: CommandId.make("cmd-u"),
            commandType: "message.dispatch",
            message: "unknown outcome",
            detail: "unknown_outcome",
          }),
        ),
      ),
    );
    await act(async () => {
      await sendRemote("/side two");
    });
    expect(test.create).toHaveBeenCalledTimes(1);

    // Third send is interrupted -> retain pending.
    test.start.mockResolvedValueOnce(AsyncResult.failure(Cause.interrupt(0)));
    await act(async () => {
      await sendRemote("/side three");
    });
    expect(test.create).toHaveBeenCalledTimes(1);

    // Fourth send fails with non-authoritative transport error carrying reason thread_not_found -> retain pending.
    test.start.mockResolvedValueOnce(
      AsyncResult.failure(
        Cause.fail(
          new OrchestrationV2DispatchCommandError({
            commandId: CommandId.make("cmd-t"),
            commandType: "message.dispatch",
            message: "transport error",
            detail: "thread_not_found",
            cause: { _tag: "Goat2CommandError", code: "internal", reason: "thread_not_found" },
          }),
        ),
      ),
    );
    await act(async () => {
      await sendRemote("/side four");
    });
    expect(test.create).toHaveBeenCalledTimes(1);

    // Fifth send fails with authoritative thread_not_found -> clears pending AND skips open on dead target!
    test.open.mockClear();
    test.start.mockResolvedValueOnce(
      AsyncResult.failure(
        Cause.fail(
          new OrchestrationV2DispatchCommandError({
            commandId: CommandId.make("cmd-nf"),
            commandType: "message.dispatch",
            message: "Thread not found",
            detail: "thread_not_found",
            cause: { _tag: "Goat2CommandError", code: "not_found", reason: "thread_not_found" },
          }),
        ),
      ),
    );
    await act(async () => {
      await sendRemote("/side five");
    });
    expect(test.create).toHaveBeenCalledTimes(1);
    expect(test.open).not.toHaveBeenCalled();

    // Sixth send now creates a fresh remote side chat (side-b).
    test.start.mockResolvedValueOnce({ _tag: "Success" });
    await act(async () => {
      await sendRemote("/side six");
    });
    expect(test.create).toHaveBeenCalledTimes(2);
    expect(test.start).toHaveBeenLastCalledWith(
      expect.objectContaining({
        input: expect.objectContaining({
          threadId: "goat2-remote:studio:side-b",
          message: expect.objectContaining({ text: "six" }),
        }),
      }),
    );
    expect(test.open).toHaveBeenCalledWith({
      environmentId: envId,
      threadId: "goat2-remote:studio:side-b",
    });
    await act(async () => root.unmount());
  } finally {
    clearRemoteSideChatForkCapability(envId, owner);
  }
});
