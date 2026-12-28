// A bot chat as one Markdown file. The log goes through the chat's own steps (projectThread, the timeline's rows with their
// folds closed, botChatRows), so the file holds what the chat shows and nothing it hides: no tool work, no thinking, no
// message between threads, no system wake.
import "../i18n/groups/botChatTools.ts";
import { crossThreadBody } from "@goat2/client/bot-input-notice";
import { resolveUserMessagePresentation } from "@goat2/client/runtime/userMessage";
import { replaceComposerContextReferences } from "../lib/composerContext/composerContextReferences.ts";
import { stripInlineMarks } from "@goat2/client/inline-mark-text";
import type { MachineRef } from "@goat2/contracts-rs";
import { botIdentityOfThread } from "../host/botIdentity.ts";
import type { HostState } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { LogLine } from "../host/wire.ts";
import { downloadPlanAsTextFile } from "../proposedPlan.ts";
import { projectGoat2Lines } from "../timeline/projectThread.ts";
import { deriveMessagesTimelineRows } from "../timeline/messages-timeline/deriveRows.ts";
import type { MessagesTimelineRow } from "../timeline/messages-timeline/types.ts";
import { latestRunOf } from "../timeline/timelineHelpers.tsx";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { getWebLocale, webT } from "../i18n/index.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import type { ChatMessage } from "../types.ts";
import { botChatRows } from "./botChatRows.ts";

export interface BotChatExportInput {
  readonly threadId: string;
  /** The whole log (botChatHistory.ts). */
  readonly lines: readonly LogLine[];
  readonly botName: string;
  readonly title: string;
  readonly exportedAt: string;
  /** The chat began as a copy: what came before it is in the other chat's log. */
  readonly forked: boolean;
  /** The name of the other bot a thread belongs to; null when it is no other bot's. */
  readonly peerBotName: (threadId: string) => string | null;
}

export interface BotChatExport {
  readonly text: string;
  /** Messages in the file, from the person and from bots. */
  readonly messages: number;
}

const when = (at: string) => uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }, getWebLocale()).format(new Date(at));
const oneLine = (text: string) => text.replace(/\s+/g, " ").trim();
const named = (key: "botChatTools.export.artifact" | "botChatTools.export.page" | "botChatTools.export.app" | "botChatTools.export.attachment", name: string | null | undefined) =>
  webT(key, { name: oneLine(name ?? "") || webT("botChatTools.export.untitled") });
const note = (text: string) => "> " + oneLine(text);

/** The rows the bot chat shows for this log. */
export function botChatExportRows({ threadId, lines, peerBotName }: Pick<BotChatExportInput, "threadId" | "lines" | "peerBotName">): MessagesTimelineRow[] {
  const projected = projectGoat2Lines(threadId, lines, undefined, undefined, true);
  const working = projected.activeRunId !== null;
  const latestRun = latestRunOf(projected.runs);
  const rows = deriveMessagesTimelineRows({
    timelineEntries: deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] }),
    latestRun,
    runningRunId: working ? latestRun?.runId ?? null : null,
    isWorking: working,
    activeTurnStartedAt: projected.activeRunStartedAt,
    openRequestIds: projected.openRequestIds,
    answeredRequestIds: projected.answeredRequestIds,
    turnDiffSummaries: [],
    supportsConversationRollback: false,
  });
  return botChatRows(rows, (sender) => peerBotName(sender) !== null, false);
}

function messageBlock(message: ChatMessage, at: string, input: BotChatExportInput): string | null {
  const attachments = (message.attachments ?? []).map((file) => note(named("botChatTools.export.attachment", file.name)));
  let speaker = input.botName;
  let body = message.text;
  if (message.role === "user") {
    const shown = resolveUserMessagePresentation(message);
    body = shown.text;
    if (shown.attribution === "guest") speaker = shown.guestName ?? webT("botChatTools.export.you");
    else if (shown.attribution === "automation") speaker = webT("botChatTools.export.routine");
    else if (shown.attribution !== null) {
      speaker = (message.senderThreadId && input.peerBotName(message.senderThreadId)) || webT("botChatTools.export.otherBot");
      body = crossThreadBody(body);
    } else speaker = webT("botChatTools.export.you");
  }
  const parts = [replaceComposerContextReferences(stripInlineMarks(body), (reference) => reference.label).trim(), ...attachments].filter((part) => part !== "");
  return parts.length === 0 ? null : "## " + oneLine(speaker) + " · " + when(at) + "\n\n" + parts.join("\n\n");
}

/** A line for what the chat shows beside messages: pages and artifacts by name, a run's end, the person's own decisions. */
function noteFor(row: MessagesTimelineRow): string | null {
  switch (row.kind) {
    case "html-render": return note(named("botChatTools.export.page", row.htmlRender.title));
    case "mcp-app": return note(named("botChatTools.export.app", row.mcpApp.tool));
    case "artifact-cards": return row.targets.map((target) => note(named("botChatTools.export.artifact", target.title))).join("\n");
    case "work": return row.groupedEntries.map((entry) => note([entry.label, entry.detail].filter(Boolean).join(": "))).join("\n");
    case "event":
      switch (row.projectedItem.item.type) {
        case "run_interrupt_result": return note(webT("botChatTools.export.stopped"));
        case "error": return note(webT("botChatTools.export.error"));
        case "human_handoff": return note(webT("botChatTools.export.handoff"));
        // Only that it was asked for: never what it is called or holds.
        case "secret_request": return note(webT("botChatTools.export.secret"));
        default: return null;
      }
    default: return null;
  }
}

export function botChatExport(input: BotChatExportInput): BotChatExport {
  const blocks: string[] = ["# " + oneLine(input.title || input.botName), note(webT("botChatTools.export.exportedAt", { when: when(input.exportedAt) }))];
  if (input.forked) blocks.push(note(webT("botChatTools.export.forked")));
  let messages = 0;
  for (const row of botChatExportRows(input)) {
    const block = row.kind === "message" ? messageBlock(row.message, row.createdAt, input)
      : row.kind === "sent-message" ? "## " + oneLine(input.botName) + " · " + when(row.createdAt) + "\n\n" + stripInlineMarks(row.text).trim()
      : noteFor(row);
    if (block === null || block === "") continue;
    if (row.kind === "message" || row.kind === "sent-message") messages++;
    blocks.push(block);
  }
  return { text: blocks.join("\n\n") + "\n", messages };
}

const NAME_CHARS = 80;

/** A file name Windows, macOS and Linux all take. */
export function botChatFilename(title: string, exportedAt: string): string {
  const safe = Array.from(title.normalize("NFC").replace(/[^\p{L}\p{M}\p{N} _-]+/gu, " ").replace(/\s+/g, " ").trim()).slice(0, NAME_CHARS).join("").trim();
  return (safe || "chat") + " " + exportedAt.slice(0, 10) + ".md";
}

export interface ChatExportFile extends BotChatExport {
  /** The chat was split off another one, whose part is not in the file. */
  readonly forked: boolean;
  readonly save: () => void;
}

/** A chat's file with what the host's cards and bots say about it. */
export function chatExportFile(state: HostState, chat: {
  readonly threadId: string;
  readonly machine: MachineRef | null;
  readonly botId: string;
  readonly botName: string;
  readonly lines: readonly LogLine[];
  readonly exportedAt: string;
}): ChatExportFile {
  const { threadId, machine, botId, botName, lines, exportedAt } = chat;
  const card = state.cards[threadKey(threadId, machine ?? undefined)];
  const title = card?.title?.trim() || botName;
  const nodeId = machine?.nodeId ?? null;
  const forked = Boolean(card?.forkedFrom);
  const file = botChatExport({
    threadId, lines, botName, title, exportedAt, forked,
    peerBotName: (sender) => {
      const bot = botIdentityOfThread(state, sender, nodeId);
      return bot !== null && (bot.botId !== botId || (bot.machine?.nodeId ?? null) !== nodeId) ? bot.name : null;
    },
  });
  return { ...file, forked, save: () => downloadPlanAsTextFile(botChatFilename(title, exportedAt), file.text) };
}
