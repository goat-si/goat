// sideChatPort.ts closing: immediate archive (no confirm modal) + 5s Undo toast + safe unarchive reconciliation.
import type { ComposerContextRecord, ThreadCard } from "@goat2/contracts-rs";
import { afterEach, expect, it, vi } from "vitest";
import { demoWorld } from "../host/demoWorld.ts";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { useSideChatStore } from "../components/sideChat/sideChatStore";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { V1SideChatCloseConfirm } from "./V1SideChatSurface.tsx";
import { askWaitingQuestions, closeSideChats, liveSideChats, newSideChat, SIDE_CHAT_ARCHIVE_UNDO_TIMEOUT_MS, useSideChatClose } from "./sideChatPort";
import { getComposerDraft } from "../composer/composerDraftStore";

const base = demoWorld().threads["t-copy"]!.card;
function card(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return { ...base, id, title: id, archivedAt: null, sideChatOf: null, parent: null, ...patch } as unknown as ThreadCard;
}

type Cards = Record<string, ThreadCard>;
type SideClient = Parameters<typeof closeSideChats>[0];
function sideCards(parent: string, sides: Record<string, Partial<ThreadCard>>): Cards {
  const cards: Cards = { [parent]: card(parent) };
  for (const [id, patch] of Object.entries(sides)) cards[id] = card(id, { sideChatOf: parent, ...patch });
  return cards;
}

const success = (value: CommandResult["value"] = {}, reqId = "r"): CommandResult =>
  ({ type: "command_result", reqId, ok: true, value });

function clientFor(cards: Cards, command: SideClient["command"]) {
  return {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command,
  } as unknown as SideClient;
}

function recordingClient(cards: Cards, reply: (body: CommandBody) => CommandResult = () => success()) {
  const commands: CommandBody[] = [];
  const client = clientFor(cards, async (body) => {
    commands.push(body);
    return reply(body);
  });
  return { client, commands };
}

function openTab(parent: string, threadId: string, title: string) {
  useRightPanelStore.getState().openSideChat(rightPanelThreadRef(parent), { threadId, title });
}

const surfaces = (parent: string) =>
  selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef(parent)).surfaces;

function undoToast(id: string) {
  const add = vi.spyOn(toastManager, "add").mockReturnValue(id);
  const close = vi.spyOn(toastManager, "close").mockImplementation(() => {});
  const options = () => add.mock.calls[0]?.[0] as {
    title?: string;
    timeout?: number;
    actionProps?: { children?: string; onClick?: () => void };
  };
  return { add, close, options };
}

afterEach(() => {
  vi.restoreAllMocks();
  useSideChatClose.setState({ confirm: null, error: null });
  useRightPanelStore.setState({ byThreadKey: {} });
});

it("shows a side chat again when another client unarchives it, even if its archived card came before the archive reply", async () => {
  const cards = sideCards("t-main", {
    "t-side": { title: "Side 1", latestAnswerExcerpt: "Talked-to reply" },
  });
  let answer!: (result: CommandResult) => void;
  const client = clientFor(cards, () => new Promise<CommandResult>((resolve) => { answer = resolve; }));
  const live = () => liveSideChats(cards, "t-main").map((shell) => shell.id);
  expect(live()).toEqual(["t-side"]);

  closeSideChats(client, "t-main", ["t-side"]);
  // The archived card arrives, and the tab reconcile runs, before the archive reply.
  cards["t-side"] = card("t-side", { title: "Side 1", sideChatOf: "t-main", archivedAt: "2026-11-29T00:00:01.000Z" });
  expect(live()).toEqual([]);
  answer(success({ threadId: "t-side" }, "r1"));
  await Promise.resolve();
  await Promise.resolve();

  cards["t-side"] = card("t-side", { title: "Side 1", sideChatOf: "t-main" });
  expect(live()).toEqual(["t-side"]);
});

it("archives a talked-to side chat immediately without confirmation modal and restores it on 5s Undo toast click", async () => {
  const cards = sideCards("t-main", {
    "t-side-1": { title: "Side 1", latestAnswerExcerpt: "Already has a conversation" },
  });
  const { client, commands } = recordingClient(cards, (body) => {
    if (body.type === "archive_thread" && body.threadId) {
      cards[body.threadId] = card(body.threadId, {
        ...cards[body.threadId],
        archivedAt: body.archived ? "2026-12-01T10:00:00.000Z" : null,
      });
    }
    return success("threadId" in body ? { threadId: body.threadId } : {});
  });
  const toast = undoToast("toast-undo-1");

  openTab("t-main", "t-side-1", "Side 1");
  closeSideChats(client, "t-main", ["t-side-1"]);

  // Never opens the confirmation modal; V1SideChatCloseConfirm is a no-op.
  expect(useSideChatClose.getState().confirm).toBeNull();
  expect(V1SideChatCloseConfirm()).toBeNull();
  expect(commands).toEqual([{ type: "archive_thread", threadId: "t-side-1", archived: true }]);

  // Shows 5-second toast with "Side 1 archived" and an "Undo" action button.
  expect(toast.add).toHaveBeenCalledTimes(1);
  const toastOptions = toast.options();
  expect(toastOptions.title).toBe("Side 1 archived");
  expect(toastOptions.timeout).toBe(SIDE_CHAT_ARCHIVE_UNDO_TIMEOUT_MS);
  expect(toastOptions.timeout).toBe(5000);
  expect(toastOptions.actionProps?.children).toBe("Undo");

  await Promise.resolve();
  await Promise.resolve();
  expect(surfaces("t-main")).toEqual([]);

  // Clicking Undo closes the toast, unarchives the side chat, and reopens its Side 1 tab.
  toastOptions.actionProps?.onClick?.();
  await vi.waitFor(() => {
    expect(commands).toContainEqual({ type: "archive_thread", threadId: "t-side-1", archived: false });
  });
  expect(toast.close).toHaveBeenCalledWith("toast-undo-1");
  expect(surfaces("t-main")).toEqual([
    { id: "side-chat:t-side-1", kind: "side-chat", threadId: "t-side-1", title: "Side 1" },
  ]);
});

it("shows a plural archived toast when closing multiple side chats and restores all on Undo", async () => {
  const cards = sideCards("t-main", {
    "t-s1": { title: "Side 1", latestAnswerExcerpt: "First answer" },
    "t-s2": { title: "Side 2", latestAnswerExcerpt: "Second answer" },
  });
  const { client, commands } = recordingClient(cards);
  const toast = undoToast("toast-undo-multi");

  closeSideChats(client, "t-main", ["t-s1", "t-s2"]);
  const toastOptions = toast.options();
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
  const cards = sideCards("t-parent-perm", {
    "t-perm-1": { title: "Side 1", archivedAt: "2026-11-30T10:05:00Z", updatedAt: "2026-11-30T10:05:00Z" },
  });
  const { client, commands } = recordingClient(cards, (body) => {
    if (body.type !== "create_side_chat") return success();
    cards["t-perm-2"] = card("t-perm-2", {
      title: body.title ?? "Side ?",
      sideChatOf: "t-parent-perm",
      updatedAt: "2026-11-30T10:06:00Z",
    });
    return success({ threadId: "t-perm-2" });
  });

  expect(newSideChat(client, "t-parent-perm")).toBe(true);
  await vi.waitFor(() => {
    expect(commands).toContainEqual({
      type: "create_side_chat",
      threadId: "t-parent-perm",
      title: "Side 2",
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
  const cards = sideCards("t-main-empty", {
    "t-empty-1": { title: "Side 1", status: "idle", latestAnswerExcerpt: "" },
  });
  const { client, commands } = recordingClient(cards, (body) => {
    if (body.type === "delete_thread" && body.threadId) delete cards[body.threadId];
    return success();
  });

  const toastAddSpy = vi.spyOn(toastManager, "add");
  openTab("t-main-empty", "t-empty-1", "Side 1");

  closeSideChats(client, "t-main-empty", ["t-empty-1"]);

  await vi.waitFor(() => {
    expect(commands).toEqual([{ type: "delete_thread", threadId: "t-empty-1" }]);
  });
  expect(toastAddSpy).not.toHaveBeenCalled();
  expect(liveSideChats(cards, "t-main-empty")).toEqual([]);
  expect(surfaces("t-main-empty")).toEqual([]);
});

it("archives and toasts only talked-to tabs when closing a mix of empty and talked-to side chats", async () => {
  const cards = sideCards("t-main-mix", {
    "t-mix-empty": { title: "Side 1", status: "idle", latestAnswerExcerpt: "" },
    "t-mix-talked": { title: "Side 2", latestAnswerExcerpt: "Real conversation" },
  });
  const { client, commands } = recordingClient(cards);

  const toastAddSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-mix");
  openTab("t-main-mix", "t-mix-empty", "Side 1");
  openTab("t-main-mix", "t-mix-talked", "Side 2");

  closeSideChats(client, "t-main-mix", ["t-mix-empty", "t-mix-talked"]);

  expect(commands).toEqual([
    { type: "delete_thread", threadId: "t-mix-empty" },
    { type: "archive_thread", threadId: "t-mix-talked", archived: true },
  ]);
  expect(toastAddSpy).toHaveBeenCalledTimes(1);
  expect((toastAddSpy.mock.calls[0]?.[0] as { title?: string }).title).toBe("Side 2 archived");
});

function pendingQuestion(
  parentId: string,
  threadId: string,
  reqId: string,
  { archive, ...capabilities }: {
    archive?: Promise<CommandResult>;
    getRemoteThreadContextSupported?: () => boolean;
  } = {},
) {
  const cards = sideCards(parentId, {});
  const sendMessage = vi.fn<Parameters<typeof askWaitingQuestions>[0]["sendMessage"]>();
  const client = {
    ...clientFor(cards, (body) => {
      if (body.type === "create_side_chat") return Promise.resolve(success({ threadId }, reqId));
      return archive ?? Promise.resolve(success());
    }),
    sendMessage,
    ...capabilities,
  };
  const waitForTab = () => vi.waitFor(() => { expect(surfaces(parentId)).toHaveLength(1); });
  const receiveCard = () => {
    cards[threadId] = card(threadId, { title: "Side 1", sideChatOf: parentId });
    askWaitingQuestions(client);
  };
  return { client, sendMessage, waitForTab, receiveCard };
}

const remoteThread = (mentionId: string): ComposerContextRecord => ({
  kind: "thread", mentionId, threadId: "thr-air-9", title: "Probe Air Recall",
  machine: { nodeId: "348ed2bc-1234-4567-89ab-0123456789ab", name: "macbookair" },
});

it("forwards local and remote @thread contextRecords from /side to the new side chat sendMessage", async () => {
  const { client, sendMessage, waitForTab, receiveCard } = pendingQuestion("t-main-ctx", "t-side-ctx-1", "r-side-ctx");
  const contextRecords: ComposerContextRecord[] = [
    { kind: "thread", mentionId: "thread_1", threadId: "thr-local-1", title: "Local Notes" },
    remoteThread("thread_2"),
  ];

  const started = newSideChat(client, "t-main-ctx", {
    prompt: "[Thread: Local Notes](thread:thr-local-1) [Thread: Probe Air Recall](thread:348ed2bc-1234-4567-89ab-0123456789ab:thr-air-9) compare",
    contextRecords,
  });
  expect(started).toBe(true);
  await waitForTab();

  // Side chat card arrives from host -> askWaitingQuestions sends the prompt WITH contextRecords.
  receiveCard();
  expect(sendMessage.mock.calls).toHaveLength(1);
  expect(sendMessage.mock.calls[0]?.[0]).toEqual({ threadId: "t-side-ctx-1" });
  expect(sendMessage.mock.calls[0]?.[4]).toEqual(contextRecords);
});

it("blocks deferred /side remote @thread send when host lacks remoteThreadContext and keeps prompt in side chat draft", async () => {
  const { client, sendMessage, waitForTab, receiveCard } = pendingQuestion(
    "t-main-legacy", "t-side-legacy-1", "r-side-legacy", { getRemoteThreadContextSupported: () => false },
  );

  const prompt = "[Thread: Probe Air Recall](thread:348ed2bc-1234-4567-89ab-0123456789ab:thr-air-9) what is it?";
  const contextRecords = [remoteThread("thread_1")];
  expect(newSideChat(client, "t-main-legacy", { prompt, contextRecords })).toBe(true);
  await waitForTab();
  receiveCard();

  expect(sendMessage).not.toHaveBeenCalled();
  expect(getComposerDraft("t-side-legacy-1").text).toBe(prompt);
  expect(useSideChatClose.getState().error?.parentId).toBe("t-main-legacy");
  expect(useSideChatClose.getState().error?.message).toContain("macbookair");
});

it("closing a side chat before its card arrives cancels the pending /side question and clears sideChatStore", async () => {
  let resolveArchive!: (r: CommandResult) => void;
  const archivePending = new Promise<CommandResult>((resolve) => {
    resolveArchive = resolve;
  });
  const { client, sendMessage, waitForTab, receiveCard } = pendingQuestion(
    "t-main-close-race", "t-side-race-1", "r-start", { archive: archivePending },
  );

  expect(
    newSideChat(client, "t-main-close-race", {
      prompt: "do not send after close",
      contextRecords: [
        { kind: "thread", mentionId: "thread_1", threadId: "thr-local", title: "Local" },
      ],
    }),
  ).toBe(true);

  await waitForTab();

  // Close the tab BEFORE the side chat card arrives (archive command stays pending).
  closeSideChats(client, "t-main-close-race", ["t-side-race-1"]);

  // Card arrives while archive is still in flight -> must NOT dispatch the cancelled question.
  receiveCard();
  expect(sendMessage).not.toHaveBeenCalled();

  // Pending prompt store must already be empty too.
  expect(
    useSideChatStore.getState().takePendingPrompt(scopedThreadKey(rightPanelThreadRef("t-side-race-1"))),
  ).toBeNull();

  resolveArchive(success({}, "r-archive"));
  await archivePending;
});
