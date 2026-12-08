import type { InteractionUpdate, ToolCall } from "@cursor/sdk";
import type { EngineHost } from "../../engine.ts";
import { assistantMessage, item, reasoning, TOOL_OUTPUT_READ_MAX_BYTES, toolOutputFields, toolValueFields } from "../../items.ts";
import type { HelperItem } from "../../protocol.ts";
import { imageBlockFromBase64, withToolImages } from "../../toolImages.ts";
import { CursorTransportFailure } from "./transportFailure.ts";

// v1 conversationSteps.ts:23-39: both SDK and native envelopes carry assistant text.
function conversationTexts(steps: readonly unknown[]): string[] {
  return steps.flatMap(step => {
    if (typeof step !== "object" || step === null) return [];
    const row = step as Record<string, unknown>;
    const value = row.type === "assistantMessage" ? row.message : row.assistantMessage;
    if (typeof value !== "object" || value === null || !("text" in value) || typeof value.text !== "string") return [];
    return value.text.trim() ? [value.text] : [];
  });
}

const CURSOR_FILE_CHANGE_PATCH_MAX_BYTES = 64 * 1024;

function buildNewFilePatch(filePath: string, fileText: string): { patch?: string; patchOmitted?: true; additions: number; deletions: number } {
  const cleanPath = filePath.replace(/^\/+/, "") || "file";
  const normalizedText = fileText.replace(/\r\n/g, "\n");
  const hasTrailingNewline = normalizedText.endsWith("\n");
  const body = hasTrailingNewline ? normalizedText.slice(0, -1) : normalizedText;
  const lines = normalizedText.length === 0 ? [] : body.split("\n");
  const header = [
    `diff --git a/${cleanPath} b/${cleanPath}`,
    "new file mode 100644",
    "--- /dev/null",
    `+++ b/${cleanPath}`,
  ];
  if (lines.length > 0) {
    header.push(`@@ -0,0 +1,${lines.length} @@`);
    for (const line of lines) header.push(`+${line}`);
    if (!hasTrailingNewline) header.push("\\ No newline at end of file");
  }
  const patch = header.join("\n");
  if (Buffer.byteLength(patch, "utf8") > CURSOR_FILE_CHANGE_PATCH_MAX_BYTES) {
    return { patchOmitted: true, additions: lines.length, deletions: 0 };
  }
  return { patch, additions: lines.length, deletions: 0 };
}

// Adapted from v1 adapter.ts:240-282, 729-856 and turnProjection.ts:290-390.
export class CursorProjection {
  #current: { kind: "assistant" | "reasoning"; id: string; text: string } | undefined;
  #next = 0;
  #seenText = false;
  #transport = new CursorTransportFailure();
  #pending = new Map<string, ToolCall>();
  #shellOutput = new Map<string, string>();
  #plans = new Map<string, string>();
  turnEnded = false;
  get transportFailure() { return this.#transport.failure; }
  private readonly turnId: string;
  private readonly sessionId: string;
  private readonly instanceId: string;
  private readonly host: EngineHost;
  constructor(turnId: string, sessionId: string, instanceId: string, host: EngineHost) {
    this.turnId = turnId; this.sessionId = sessionId; this.instanceId = instanceId; this.host = host;
  }

  private base(id: string, nativeId = id, status: "completed" | "failed" | "interrupted" = "completed") {
    return { id, turnId: this.turnId, driver: "cursor", nativeId, now: this.host.now(), status };
  }
  private id(kind: string) { return `${this.sessionId}:${this.turnId}:${kind}:${++this.#next}`; }
  private emit(value: HelperItem, nativeId: string) {
    this.host.emit({ type: "item_completed", turnId: this.turnId, item: value, locator: { turnId: this.turnId, itemId: nativeId } });
  }
  flush() {
    const s = this.#current;
    if (!s) return;
    this.#current = undefined;
    this.emit(s.kind === "assistant" ? assistantMessage(this.base(s.id), s.text) : reasoning(this.base(s.id), s.text), s.id);
  }
  private text(kind: "assistant" | "reasoning", text: string) {
    if (this.#current?.kind !== kind) { this.flush(); if (kind === "assistant") this.#transport = new CursorTransportFailure(); }
    this.#current ??= { kind, id: this.id(kind), text: "" };
    this.#current.text += text;
    if (kind === "assistant") {
      this.#seenText = true;
      this.#transport.push(text);
      this.host.emit({ type: "text_delta", turnId: this.turnId, itemId: this.#current.id, text });
    } else this.host.emit({ type: "content_delta", turnId: this.turnId, itemId: this.#current.id, streamKind: "reasoning_text", text });
  }
  update(update: InteractionUpdate) {
    if (update.type === "turn-ended") this.turnEnded = true;
    else if (["step-started", "user-message-appended", "text-delta", "thinking-delta", "partial-tool-call", "tool-call-started"].includes(update.type)) this.turnEnded = false;
    switch (update.type) {
      case "text-delta": this.text("assistant", update.text); break;
      case "thinking-delta": this.text("reasoning", update.text); break;
      case "thinking-completed": case "step-completed": case "turn-ended": this.flush(); break;
      case "tool-call-started": case "partial-tool-call":
        this.flush();
        if (update.type === "partial-tool-call" && update.toolCall.type === "task") break;
        if (update.toolCall.type === "createPlan") {
          const previous = this.#plans.get(update.callId) ?? "";
          const plan = update.toolCall.args.plan;
          if (plan.startsWith(previous) && plan.length > previous.length) {
            this.host.emit({ type: "content_delta", turnId: this.turnId, itemId: `${this.sessionId}:${this.turnId}:tool:${update.callId}`, streamKind: "plan_text", text: plan.slice(previous.length) });
            this.#plans.set(update.callId, plan);
          }
        }
        if (update.toolCall.type === "task" && !this.#pending.has(update.callId)) this.subagent(update.callId, update.toolCall, "running");
        this.#pending.set(update.callId, update.toolCall);
        break;
      case "tool-call-completed":
        this.flush();
        this.#pending.delete(update.callId);
        this.#plans.delete(update.callId);
        if (update.toolCall.type === "task") this.subagent(update.callId, update.toolCall, update.toolCall.result?.status === "error" ? "failed" : "completed");
        this.tool(update.callId, update.toolCall); break;
      case "shell-output-delta": {
        const id = typeof update.event.toolCallId === "string" ? update.event.toolCallId : [...this.#pending].findLast(([, call]) => call.type === "shell")?.[0];
        const value = update.event.value;
        if (id && this.#pending.get(id)?.type === "shell" && (update.event.case === "stdout" || update.event.case === "stderr") && typeof value === "object" && value !== null && "data" in value && typeof value.data === "string") {
          this.host.emit({ type: "content_delta", turnId: this.turnId, itemId: `${this.sessionId}:${this.turnId}:tool:${id}`, streamKind: "command_output", text: value.data });
          // Collected whole for the finished item (the store makes the one cut); past the read
          // bound only the length matters, since that output is omitted. Once past it the kept
          // text is left alone: appending and cutting again copied all 64 MiB per chunk (#3589).
          const kept = this.#shellOutput.get(id) ?? "";
          if (kept.length <= TOOL_OUTPUT_READ_MAX_BYTES) {
            const output = kept + value.data;
            this.#shellOutput.set(id, output.length > TOOL_OUTPUT_READ_MAX_BYTES ? output.slice(0, TOOL_OUTPUT_READ_MAX_BYTES + 1) : output);
          }
        }
        break;
      }
    }
  }
  fallback(text: string | undefined) { if (!this.#seenText && text) this.text("assistant", text); }
  finalize(status: "completed" | "failed" | "interrupted") {
    this.flush();
    for (const [callId, call] of this.#pending) {
      const finalStatus = status === "interrupted" ? "interrupted" : "failed";
      if (call.type === "task") this.subagent(callId, call, finalStatus);
      this.tool(callId, call, finalStatus);
    }
    this.#pending.clear();
    this.#plans.clear();
  }
  private subagent(callId: string, call: Extract<ToolCall, { type: "task" }>, status: "running" | "completed" | "failed" | "interrupted") {
    this.host.emit({ type: "subagent_update", turnId: this.turnId, subagentId: call.args.agentId ?? callId,
      status,
      title: call.args.description || null, progress: null });
  }
  private tool(callId: string, call: ToolCall, finalStatus?: "failed" | "interrupted") {
    const id = `${this.sessionId}:${this.turnId}:tool:${callId}`;
    const failed = call.result?.status === "error" || (call.type === "shell" && call.result?.status === "success" && call.result.value.exitCode !== 0) || (call.type === "mcp" && call.result?.status === "success" && call.result.value.isError);
    const base = this.base(id, callId, finalStatus ?? (failed ? "failed" : "completed"));
    let result: HelperItem;
    // A generated image comes back inline (GenerateImageSuccess { filePath, imageData }): the row
    // shows it, as a Codex image generation row does (lane ENG-MEDIA); GOAT 1 showed only the file.
    const generated = call.type === "generateImage" && call.result?.status === "success" && !finalStatus
      ? { filePath: call.result.value.filePath, image: imageBlockFromBase64(call.result.value.imageData) }
      : undefined;
    if (generated?.image) {
      result = item(base, "dynamic_tool", { toolName: "generateImage", input: call.args as never,
        ...toolValueFields(withToolImages(generated.filePath, [generated.image]) as never),
        ...(generated.filePath ? { toolSummary: generated.filePath } : {}) });
      this.emit(result, callId);
      return;
    }
    switch (call.type) {
      case "shell": {
        const value = call.result?.status === "success" ? call.result.value : undefined;
        const output = (value ? [value.stdout, value.stderr].filter(part => typeof part === "string" && part.length > 0).join("\n") : "") || (this.#shellOutput.get(callId) ?? "");
        this.#shellOutput.delete(callId);
        result = item(base, "command_execution", { input: call.args.command, ...toolOutputFields(output), ...(typeof value?.exitCode === "number" ? { exitCode: value.exitCode } : {}) }); break;
      }
      case "edit": case "write": case "delete": case "generateImage":
        result = item(base, "file_change", { fileName: call.type === "generateImage" ? call.args.filePath ?? "generated-image" : call.args.path,
          ...(call.type === "edit" && call.result?.status === "success" ? {
            ...(call.result.value.diffString === undefined ? {} : { diffStr: call.result.value.diffString }),
            ...(call.result.value.linesAdded === undefined ? {} : { additions: call.result.value.linesAdded }),
            ...(call.result.value.linesRemoved === undefined ? {} : { deletions: call.result.value.linesRemoved }),
          } : call.type === "write" && call.result?.status === "success" && typeof call.args.fileText === "string" ? {
            ...buildNewFilePatch(call.args.path, call.args.fileText),
            ...(typeof call.result.value.linesCreated === "number" ? { additions: call.result.value.linesCreated } : {}),
          } : {}) }); break;
      case "createPlan": result = item(base, "proposed_plan", { planId: id, markdown: call.args.plan, streaming: false }); break;
      case "updateTodos": {
        const todos = call.result?.status === "success" ? call.result.value.todos : call.args.todos;
        const steps = todos.filter(t => t.status !== "cancelled" && t.content.trim()).map((t, i) => ({ id: `todo-${i + 1}`, text: t.content, status: t.status === "inProgress" ? "running" as const : t.status === "completed" ? "completed" as const : "pending" as const }));
        result = item(base, "todo_list", { planId: id, steps }); break;
      }
      case "task": {
        const value = call.result?.status === "success" ? call.result.value : undefined;
        const parts = [...conversationTexts(value?.conversationSteps ?? []), ...(value?.resultSuffix ? [value.resultSuffix] : [])].filter(part => part.trim());
        result = item(base, "subagent", { subagentId: call.args.agentId ?? callId, origin: "provider_native", driver: "cursor", providerInstanceId: this.instanceId, childThreadId: null, prompt: call.args.prompt, result: parts.length ? parts.join("\n") : null }); break;
      }
      default: {
        const name = call.type === "read" ? "Read" : call.type === "mcp" ? `mcp__${call.args.providerIdentifier ?? "mcp"}__${call.args.toolName ?? "unknown"}` : call.type;
        const output = call.result?.status === "success" && call.type === "mcp"
          ? { ...call.result.value, content: call.result.value.content?.map(part => part.image?.mimeType ? { type: "image", mimeType: part.image.mimeType, data: part.image.data } : part) }
          : call.result?.status === "success" ? call.result.value : undefined;
        result = item(base, "dynamic_tool", { toolName: name, input: (call.type === "mcp" ? call.args.args ?? {} : call.args) as never,
          ...toolValueFields(output as never) });
      }
    }
    this.emit(result, callId);
  }
}
