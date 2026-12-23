import {
  resolveGoatMcpItemCall,
  resolveGoatMcpShippedToolId,
} from "@goat2/client/runtime/shared/goatMcpToolPresentation";

import type { OrchestrationV2TurnItem } from "@goat2/contracts";

import type { WorkLogEntry } from "../../session-logic";
import { isRecord } from "~/lib/records.ts";

/** A goat tool call that started or messaged other threads, read from its arguments and result. */
export interface GoatThreadCall {
  readonly kind: "launch" | "create_many" | "ssh_launch" | "task" | "send";
  readonly entryId: string;
  readonly runId: string | null;
  /** The threads the call reached, in result order. */
  readonly threadIds: readonly string[];
  /** thread.send: the message it delivered. */
  readonly messageId: string | null;
  /**
   * The other machine the call reached: a remote send's result names it, a remote launch's names it with the peer's
   * node id. A local launch's result names this machine (remote_dispatch.rs thread_launch), so it counts as no host.
   */
  readonly host: string | null;
  /** The peer's node id when the call ran on another machine over Pen 2 (the result's peerNodeId). */
  readonly nodeId: string | null;
  readonly title: string | null;
  /** thread.send: the text it sent, from the call's own input. */
  readonly sentText: string | null;
  /** thread.send: the host's own one-line preview, with secrets taken out. It goes before one made from sentText. */
  readonly messagePreview: string | null;
  /** The bot whose own chat it reached, when the host names it (never a thread a bot started). */
  readonly bot: { readonly botId: string; readonly name: string } | null;
  /**
   * Whether the result read here is the whole result, so host and nodeId say where the threads are. The host keeps a
   * tool's output out of the log (thread-store blob.rs prepare_item, outputOmitted) and the timeline gets only its
   * compact metadata (projectThread.ts), which keeps the thread ids but not host or peerNodeId: such a call names no
   * machine until its kept output is read (get_turn_item).
   */
  readonly placed: boolean;
}

const KIND_BY_TOOL: Record<string, GoatThreadCall["kind"]> = {
  goat_thread_launch: "launch",
  create_threads: "create_many",
  goat_ssh_thread_launch: "ssh_launch",
  // task.create: a remote one starts its thread on the other machine and its result names it the same way.
  delegate_task: "task",
  goat_thread_send: "send",
};

const text = (value: unknown) => (typeof value === "string" && value.length > 0 ? value : null);

// Tool results arrive as the value itself, an MCP envelope, or JSON text inside one.
function resultValue(output: unknown): unknown {
  if (typeof output === "string") {
    try {
      return resultValue(JSON.parse(output));
    } catch {
      return null;
    }
  }
  if (!isRecord(output)) return output;
  if (isRecord(output.structuredContent)) return resultValue(output.structuredContent);
  if (output.status === "ok" && "value" in output) return resultValue(output.value);
  if (Array.isArray(output.content)) {
    const first: unknown = output.content[0];
    return isRecord(first) ? resultValue(first.text) : null;
  }
  return output;
}

// Providers spell GOAT tools differently (goat.x, goat:x, mcp__goat__x, goat-<id>_x).
function toolKind(toolName: string | null | undefined): GoatThreadCall["kind"] | null {
  const id = resolveGoatMcpShippedToolId(toolName);
  return id === null ? null : (KIND_BY_TOOL[id] ?? null);
}

/** The thread call a work entry made, or null when it is another tool or has no result yet. */
export function goatThreadCallOf(entry: WorkLogEntry): GoatThreadCall | null {
  const item = entry.structuredPayload;
  return item === undefined ? null : goatThreadCallOfItem(item, entry.id, entry.runId ?? null);
}

/** The thread call a turn item made (a timeline row's, or the kept item get_turn_item returns). */
export function goatThreadCallOfItem(
  item: OrchestrationV2TurnItem,
  entryId: string,
  runId: string | null,
): GoatThreadCall | null {
  if (item.type !== "dynamic_tool" || item.status !== "completed") return null;
  const call = resolveGoatMcpItemCall(item);
  const kind = toolKind(call.toolName);
  if (kind === null) return null;
  const args = isRecord(call.input) ? call.input : {};
  const result = resultValue(item.output);
  const records = isRecord(result)
    ? Array.isArray(result.threads)
      ? result.threads.filter(isRecord)
      : [result]
    : [];
  const threadIds = records.flatMap((record) => {
    const id =
      text(record.threadId) ?? (isRecord(record.thread) ? text(record.thread.threadId) : null);
    return id === null ? [] : [id];
  });
  if (threadIds.length === 0) return null;
  const first = records[0] ?? {};
  const nodeId = text(first.peerNodeId);
  // The live result says targetBotId; the log's compact copy (outputMeta.threads) says botId.
  const botId = text(first.targetBotId) ?? text(first.botId);
  return {
    kind,
    entryId,
    runId,
    threadIds,
    messageId: kind === "send" ? text(first.messageId) : null,
    host: kind === "send" || nodeId !== null ? text(first.host) : null,
    nodeId,
    title: text(args.title) ?? text(first.title),
    sentText: kind === "send" ? text(args.text) : null,
    messagePreview: kind === "send" ? text(first.messagePreview) : null,
    bot: kind === "send" && botId !== null ? { botId, name: text(first.targetBotName) ?? text(first.botName) ?? botId } : null,
    placed: item.outputOmitted !== true,
  };
}
