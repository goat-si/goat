// sideChatPort.ts closing: immediate archive (no confirm modal) + 5s Undo toast + safe unarchive reconciliation.
import type { ComposerContextRecord, ThreadCard } from "@goat2/contracts-rs";
import { afterEach, expect, it, vi } from "vitest";
import { demoWorld } from "../host/demoWorld.ts";
import type { CommandResult } from "../host/wire.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { scopedThreadKey } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { useSideChatStore } from "../components/sideChat/sideChatStore";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { V1SideChatCloseConfirm } from "./V1SideChatSurface.tsx";
import { askWaitingQuestions, closeSideChats, liveSideChats, newSideChat, SIDE_CHAT_ARCHIVE_UNDO_TIMEOUT_MS, useSideChatClose } from "./sideChatPort";
import { useSideChatDrafts } from "./sideChatDrafts";

const base = demoWorld().threads["t-copy"]!.card;
function card(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return { ...base, id, title: id, archivedAt: null, sideChatOf: null, parent: null, ...patch } as unknown as ThreadCard;
}

afterEach(() => {
  vi.restoreAllMocks();
  useSideChatClose.setState({ confirm: null, error: null });
  useRightPanelStore.setState({ byThreadKey: {} });
});

it("shows a side chat again when another client unarchives it, even if its archived card came before the archive reply", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main": card("t-main"),
    "t-side": card("t-side", {
      title: "Side 1",
      sideChatOf: "t-main",
      latestAnswerExcerpt: "Talked-to reply",
    }),
  };
  let answer!: (result: CommandResult) => void;
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: () => new Promise<CommandResult>((resolve) => { answer = resolve; }),
  } as unknown as Parameters<typeof closeSideChats>[0];
  const live = () => liveSideChats(cards, "t-main").map((shell) => shell.id);
  expect(live()).toEqual(["t-side"]);

  closeSideChats(client, "t-main", ["t-side"]);
  // The archived card arrives, and the tab reconcile runs, before the archive reply.
  cards["t-side"] = card("t-side", { title: "Side 1", sideChatOf: "t-main", archivedAt: "2026-11-29T00:00:01.000Z" });
  expect(live()).toEqual([]);
  answer({ type: "command_result", reqId: "r1", ok: true, value: { threadId: "t-side" } } as unknown as CommandResult);
  await Promise.resolve();
  await Promise.resolve();

  cards["t-side"] = card("t-side", { title: "Side 1", sideChatOf: "t-main" });
  expect(live()).toEqual(["t-side"]);
});

it("archives a talked-to side chat immediately without confirmation modal and restores it on 5s Undo toast click", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main": card("t-main"),
    "t-side-1": card("t-side-1", {
      title: "Side 1",
      sideChatOf: "t-main",
      latestAnswerExcerpt: "Already has a conversation",
    }),
  };
  const commands: unknown[] = [];
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: async (body: { type: string; threadId?: string; archived?: boolean }) => {
      commands.push(body);
      if (body.type === "archive_thread" && body.threadId) {
        cards[body.threadId] = card(body.threadId, {
          ...cards[body.threadId],
          archivedAt: body.archived ? "2026-12-01T10:00:00.000Z" : null,
        });
      }
      return { type: "command_result", reqId: "r", ok: true, value: { threadId: body.threadId } } as unknown as CommandResult;
    },
  } as unknown as Parameters<typeof closeSideChats>[0];

  const toastAddSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-undo-1");
  const toastCloseSpy = vi.spyOn(toastManager, "close").mockImplementation(() => {});

  useRightPanelStore.getState().openSideChat(rightPanelThreadRef("t-main"), { threadId: "t-side-1", title: "Side 1" });
  closeSideChats(client, "t-main", ["t-side-1"]);

  // Never opens the confirmation modal; V1SideChatCloseConfirm is a no-op.
  expect(useSideChatClose.getState().confirm).toBeNull();
  expect(V1SideChatCloseConfirm()).toBeNull();
  expect(commands).toEqual([{ type: "archive_thread", threadId: "t-side-1", archived: true }]);

  // Shows 5-second toast with "Side 1 archived" and an "Undo" action button.
  expect(toastAddSpy).toHaveBeenCalledTimes(1);
  const toastOptions = toastAddSpy.mock.calls[0]?.[0] as {
    title?: string;
    timeout?: number;
    actionProps?: { children?: string; onClick?: () => void };
  };
  expect(toastOptions.title).toBe("Side 1 archived");
  expect(toastOptions.timeout).toBe(SIDE_CHAT_ARCHIVE_UNDO_TIMEOUT_MS);
  expect(toastOptions.timeout).toBe(5000);
  expect(toastOptions.actionProps?.children).toBe("Undo");

  await Promise.resolve();
  await Promise.resolve();
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-main")).surfaces).toEqual([]);

  // Clicking Undo closes the toast, unarchives the side chat, and reopens its Side 1 tab.
  toastOptions.actionProps?.onClick?.();
  await vi.waitFor(() => {
    expect(commands).toContainEqual({ type: "archive_thread", threadId: "t-side-1", archived: false });
  });
  expect(toastCloseSpy).toHaveBeenCalledWith("toast-undo-1");
  expect(
    selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-main")).surfaces,
  ).toEqual([{ id: "side-chat:t-side-1", kind: "side-chat", threadId: "t-side-1", title: "Side 1" }]);
});

it("shows a plural archived toast when closing multiple side chats and restores all on Undo", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main": card("t-main"),
    "t-s1": card("t-s1", { title: "Side 1", sideChatOf: "t-main", latestAnswerExcerpt: "First answer" }),
    "t-s2": card("t-s2", { title: "Side 2", sideChatOf: "t-main", latestAnswerExcerpt: "Second answer" }),
  };
  const commands: unknown[] = [];
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: async (body: unknown) => {
      commands.push(body);
      return { type: "command_result", reqId: "r", ok: true, value: {} } as unknown as CommandResult;
    },
  } as unknown as Parameters<typeof closeSideChats>[0];

  const toastAddSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-undo-multi");
  vi.spyOn(toastManager, "close").mockImplementation(() => {});

  closeSideChats(client, "t-main", ["t-s1", "t-s2"]);
  const toastOptions = toastAddSpy.mock.calls[0]?.[0] as {
    title?: string;
    timeout?: number;
    actionProps?: { children?: string; onClick?: () => void };
  };
  expect(toastOptions.title).toBe("2 side chats archived");
  expect(toastOptions.timeout).toBe(5000);

  toastOptions.actionProps?.onClick?.();
  await vi.waitFor(() => {
    expect(commands).toContainEqual({ type: "archive_thread", threadId: "t-s1", archived: false });
    expect(commands).toContainEqual({ type: "archive_thread", threadId: "t-s2", archived: false });
  });
});

it("counts archived siblings when numbering new side chats and keeps labels permanent across restore", async () => {
  const { newSideChat, resolvePermanentSideChatLabels } = await import("./sideChatPort");
  const cards: Record<string, ThreadCard> = {
    "t-parent-perm": card("t-parent-perm"),
    "t-perm-1": card("t-perm-1", {
      title: "Side 1",
      sideChatOf: "t-parent-perm",
      archivedAt: "2026-11-30T10:05:00Z",
      updatedAt: "2026-11-30T10:05:00Z",
    }),
  };
  const commands: unknown[] = [];
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: async (body: { type: string; title?: string }) => {
      commands.push(body);
      if (body.type === "start_thread") {
        cards["t-perm-2"] = card("t-perm-2", {
          title: body.title ?? "Side ?",
          sideChatOf: "t-parent-perm",
          updatedAt: "2026-11-30T10:06:00Z",
        });
        return { type: "command_result", reqId: "r", ok: true, value: { threadId: "t-perm-2" } } as unknown as CommandResult;
      }
      return { type: "command_result", reqId: "r", ok: true, value: {} } as unknown as CommandResult;
    },
  } as unknown as Parameters<typeof newSideChat>[0];

  expect(newSideChat(client, "t-parent-perm")).toBe(true);
  await vi.waitFor(() => {
    expect(commands).toContainEqual({
      type: "start_thread",
      kind: "user",
      title: "Side 2",
      sideChatOf: "t-parent-perm",
    });
  });

  // Simulating restore bumping updatedAt on t-perm-1 must NEVER swap Side 1 and Side 2.
  cards["t-perm-1"] = {
    ...cards["t-perm-1"]!,
    archivedAt: null,
    title: "Investigated auth timeout bug",
    updatedAt: "2026-11-30T10:10:00Z",
  };
  const labels = resolvePermanentSideChatLabels(cards, "t-parent-perm");
  expect(labels.get("t-perm-1")).toBe("Side 1");
  expect(labels.get("t-perm-2")).toBe("Side 2");
});

it("deletes an empty never-talked-to side chat quietly without archiving or showing a toast", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main-empty": card("t-main-empty"),
    "t-empty-1": card("t-empty-1", {
      title: "Side 1",
      sideChatOf: "t-main-empty",
      status: "idle",
      latestAnswerExcerpt: "",
    }),
  };
  const commands: unknown[] = [];
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: async (body: { type: string; threadId?: string }) => {
      commands.push(body);
      if (body.type === "delete_thread" && body.threadId) {
        delete cards[body.threadId];
      }
      return { type: "command_result", reqId: "r", ok: true, value: {} } as unknown as CommandResult;
    },
  } as unknown as Parameters<typeof closeSideChats>[0];

  const toastAddSpy = vi.spyOn(toastManager, "add");
  useRightPanelStore
    .getState()
    .openSideChat(rightPanelThreadRef("t-main-empty"), { threadId: "t-empty-1", title: "Side 1" });

  closeSideChats(client, "t-main-empty", ["t-empty-1"]);

  await vi.waitFor(() => {
    expect(commands).toEqual([{ type: "delete_thread", threadId: "t-empty-1" }]);
  });
  expect(toastAddSpy).not.toHaveBeenCalled();
  expect(liveSideChats(cards, "t-main-empty")).toEqual([]);
  expect(
    selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-main-empty")).surfaces,
  ).toEqual([]);
});

it("archives and toasts only talked-to tabs when closing a mix of empty and talked-to side chats", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main-mix": card("t-main-mix"),
    "t-mix-empty": card("t-mix-empty", {
      title: "Side 1",
      sideChatOf: "t-main-mix",
      status: "idle",
      latestAnswerExcerpt: "",
    }),
    "t-mix-talked": card("t-mix-talked", {
      title: "Side 2",
      sideChatOf: "t-main-mix",
      latestAnswerExcerpt: "Real conversation",
    }),
  };
  const commands: unknown[] = [];
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: async (body: unknown) => {
      commands.push(body);
      return { type: "command_result", reqId: "r", ok: true, value: {} } as unknown as CommandResult;
    },
  } as unknown as Parameters<typeof closeSideChats>[0];

  const toastAddSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-mix");
  useRightPanelStore
    .getState()
    .openSideChat(rightPanelThreadRef("t-main-mix"), { threadId: "t-mix-empty", title: "Side 1" });
  useRightPanelStore
    .getState()
    .openSideChat(rightPanelThreadRef("t-main-mix"), { threadId: "t-mix-talked", title: "Side 2" });

  closeSideChats(client, "t-main-mix", ["t-mix-empty", "t-mix-talked"]);

  expect(commands).toEqual([
    { type: "delete_thread", threadId: "t-mix-empty" },
    { type: "archive_thread", threadId: "t-mix-talked", archived: true },
  ]);
  expect(toastAddSpy).toHaveBeenCalledTimes(1);
  expect((toastAddSpy.mock.calls[0]?.[0] as { title?: string }).title).toBe("Side 2 archived");
});

it("forwards local and remote @thread contextRecords from /side to the new side chat sendMessage", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main-ctx": card("t-main-ctx"),
  };
  const sentCalls: Array<{
    target: unknown;
    text: string;
    mode: unknown;
    attachments: unknown;
    contextRecords: unknown;
  }> = [];
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: async (body: { type?: string }) => {
      if (body.type === "start_thread") {
        return {
          type: "command_result",
          reqId: "r-side-ctx",
          ok: true,
          value: { threadId: "t-side-ctx-1" },
        } as unknown as CommandResult;
      }
      return { type: "command_result", reqId: "r", ok: true, value: {} } as unknown as CommandResult;
    },
    sendMessage: (
      target: unknown,
      text: string,
      mode: unknown,
      attachments?: unknown,
      contextRecords?: unknown,
    ) => {
      sentCalls.push({ target, text, mode, attachments, contextRecords });
    },
  };

  const contextRecords: ComposerContextRecord[] = [
    { kind: "thread", mentionId: "thread_1", threadId: "thr-local-1", title: "Local Notes" },
    {
      kind: "thread",
      mentionId: "thread_2",
      threadId: "thr-air-9",
      title: "Probe Air Recall",
      machine: { nodeId: "348ed2bc-1234-4567-89ab-0123456789ab", name: "macbookair" },
    },
  ];

  const started = newSideChat(client as unknown as Parameters<typeof newSideChat>[0], "t-main-ctx", {
    prompt: "[Thread: Local Notes](thread:thr-local-1) [Thread: Probe Air Recall](thread:348ed2bc-1234-4567-89ab-0123456789ab:thr-air-9) compare",
    contextRecords,
  });
  expect(started).toBe(true);

  await vi.waitFor(() => {
    expect(
      selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-main-ctx")).surfaces,
    ).toHaveLength(1);
  });

  // Side chat card arrives from host -> askWaitingQuestions sends the prompt WITH contextRecords.
  cards["t-side-ctx-1"] = card("t-side-ctx-1", { title: "Side 1", sideChatOf: "t-main-ctx" });
  askWaitingQuestions(client as unknown as Parameters<typeof askWaitingQuestions>[0]);

  expect(sentCalls).toHaveLength(1);
  expect(sentCalls[0]?.target).toEqual({ threadId: "t-side-ctx-1" });
  expect(sentCalls[0]?.contextRecords).toEqual(contextRecords);
});

it("blocks deferred /side remote @thread send when host lacks remoteThreadContext and keeps prompt in side chat draft", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main-legacy": card("t-main-legacy"),
  };
  const sendMessage = vi.fn();
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    getRemoteThreadContextSupported: () => false,
    command: async (body: { type?: string }) => {
      if (body.type === "start_thread") {
        return {
          type: "command_result",
          reqId: "r-side-legacy",
          ok: true,
          value: { threadId: "t-side-legacy-1" },
        } as unknown as CommandResult;
      }
      return { type: "command_result", reqId: "r", ok: true, value: {} } as unknown as CommandResult;
    },
    sendMessage,
  };

  const prompt = "[Thread: Probe Air Recall](thread:348ed2bc-1234-4567-89ab-0123456789ab:thr-air-9) what is it?";
  const contextRecords: ComposerContextRecord[] = [
    {
      kind: "thread",
      mentionId: "thread_1",
      threadId: "thr-air-9",
      title: "Probe Air Recall",
      machine: { nodeId: "348ed2bc-1234-4567-89ab-0123456789ab", name: "macbookair" },
    },
  ];
  expect(
    newSideChat(client as unknown as Parameters<typeof newSideChat>[0], "t-main-legacy", {
      prompt,
      contextRecords,
    }),
  ).toBe(true);

  await vi.waitFor(() => {
    expect(
      selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-main-legacy")).surfaces,
    ).toHaveLength(1);
  });

  cards["t-side-legacy-1"] = card("t-side-legacy-1", { title: "Side 1", sideChatOf: "t-main-legacy" });
  askWaitingQuestions(client as unknown as Parameters<typeof askWaitingQuestions>[0]);

  expect(sendMessage).not.toHaveBeenCalled();
  expect(useSideChatDrafts.getState().byThread["t-side-legacy-1"]).toBe(prompt);
  expect(useSideChatClose.getState().error?.parentId).toBe("t-main-legacy");
  expect(useSideChatClose.getState().error?.message).toContain("macbookair");
});

it("closing a side chat before its card arrives cancels the pending /side question and clears sideChatStore", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main-close-race": card("t-main-close-race"),
  };
  const sendMessage = vi.fn();
  let resolveArchive!: (r: CommandResult) => void;
  const archivePending = new Promise<CommandResult>((resolve) => {
    resolveArchive = resolve;
  });
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: (body: { type?: string }) => {
      if (body.type === "start_thread") {
        return Promise.resolve({
          type: "command_result",
          reqId: "r-start",
          ok: true,
          value: { threadId: "t-side-race-1" },
        } as unknown as CommandResult);
      }
      return archivePending;
    },
    sendMessage,
  };

  expect(
    newSideChat(client as unknown as Parameters<typeof newSideChat>[0], "t-main-close-race", {
      prompt: "do not send after close",
      contextRecords: [
        { kind: "thread", mentionId: "thread_1", threadId: "thr-local", title: "Local" },
      ],
    }),
  ).toBe(true);

  await vi.waitFor(() => {
    expect(
      selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-main-close-race")).surfaces,
    ).toHaveLength(1);
  });

  // Close the tab BEFORE the side chat card arrives (archive command stays pending).
  closeSideChats(client as unknown as Parameters<typeof closeSideChats>[0], "t-main-close-race", ["t-side-race-1"]);

  // Card arrives while archive is still in flight -> must NOT dispatch the cancelled question.
  cards["t-side-race-1"] = card("t-side-race-1", { title: "Side 1", sideChatOf: "t-main-close-race" });
  askWaitingQuestions(client as unknown as Parameters<typeof askWaitingQuestions>[0]);
  expect(sendMessage).not.toHaveBeenCalled();

  // Pending prompt store must already be empty too.
  expect(
    useSideChatStore.getState().takePendingPrompt(scopedThreadKey(rightPanelThreadRef("t-side-race-1"))),
  ).toBeNull();

  resolveArchive({ type: "command_result", reqId: "r-archive", ok: true, value: {} } as unknown as CommandResult);
  await archivePending;
});
