import { HTML_RENDER_TOOL_NAME } from "@goat/shared/htmlRender";
import type { OrchestrationV2ExecutionNode, OrchestrationV2TurnItem } from "@goat/contracts";
import { splitsSurrogatePair } from "@goat/shared/assistantCitations";
import { resolveGoatMcpToolId } from "@goat/shared/goatMcpToolPresentation";
import { formatReadToolLabel, formatSearchToolLabel } from "@goat/shared/toolActivity";
import { imageBlockFromDataUrl, MAX_TOOL_OUTPUT_IMAGES } from "@goat/shared/toolOutput";
import type { ToolPart } from "@opencode-ai/sdk/v2";
import { recordValue } from "./records.ts";

// Search results stay on the timeline wire, so keep their text a preview.
const SEARCH_PREVIEW_MAX_CHARS = 8_000;

const searchPreview = (output: string) =>
  output.slice(
    0,
    splitsSurrogatePair(output, SEARCH_PREVIEW_MAX_CHARS)
      ? SEARCH_PREVIEW_MAX_CHARS - 1
      : SEARCH_PREVIEW_MAX_CHARS,
  );

export function openCodeToolTitle(part: ToolPart): string | null {
  return part.state.status === "running" || part.state.status === "completed"
    ? (part.state.title ?? null)
    : null;
}

export function toolModel(part: ToolPart): string | null {
  const metadata =
    part.state.status === "running" ||
    part.state.status === "completed" ||
    part.state.status === "error"
      ? part.state.metadata
      : undefined;
  const model = recordValue(metadata, "model");
  const providerId = recordString(model, "providerID", "providerId");
  const modelId = recordString(model, "modelID", "modelId", "id");
  return providerId !== undefined && modelId !== undefined ? `${providerId}/${modelId}` : null;
}

export function taskSessionId(part: ToolPart): string | null {
  const metadata =
    part.state.status === "running" ||
    part.state.status === "completed" ||
    part.state.status === "error"
      ? part.state.metadata
      : undefined;
  return recordString(metadata, "sessionId", "sessionID") ?? null;
}

type ToolItemBase = Omit<
  Extract<OrchestrationV2TurnItem, { type: "dynamic_tool" }>,
  "type" | "toolName" | "input" | "output"
>;

/**
 * OpenCode returns an MCP tool's images, such as computer-use screenshots, as file attachments
 * beside the text output. Base64 data URLs become image blocks after the text; a path or remote
 * URL is never fetched. Oversize images are left to the tool-output asset path, which strips them.
 */
export function openCodeToolOutputWithImages(
  output: string | undefined,
  fileUrls: ReadonlyArray<string> | undefined,
): string | ReadonlyArray<unknown> | undefined {
  const images = (fileUrls ?? [])
    .flatMap((url) => imageBlockFromDataUrl(url) ?? [])
    .slice(0, MAX_TOOL_OUTPUT_IMAGES);
  if (images.length === 0) return output;
  return [...(output ? [{ type: "text", text: output }] : []), ...images];
}

/** The text and attached file URLs of an OpenCode 1 tool state. */
export function openCodeToolStateResult(state: ToolPart["state"]): {
  readonly output: string | undefined;
  readonly fileUrls: ReadonlyArray<string> | undefined;
} {
  if (state.status === "completed")
    return { output: state.output, fileUrls: state.attachments?.map((file) => file.url) };
  return { output: state.status === "error" ? state.error : undefined, fileUrls: undefined };
}

/** OpenCode 2 puts a tool's files in its content beside the text parts. */
export const openCodeFileUris = (
  content: ReadonlyArray<{ readonly type: string; readonly uri?: string }>,
) => content.flatMap((part) => (part.type === "file" && part.uri ? [part.uri] : []));

export interface OpenCodeToolResult {
  readonly output: string | undefined;
  readonly nativeTaskId?: string;
  readonly fileUrls?: ReadonlyArray<string>;
  readonly metadata: unknown;
}

function openCodeToolProjectionKind(
  toolName: string,
): "command_execution" | "file_change" | "file_search" | "web_search" | "dynamic_tool" {
  if (toolName.startsWith("mcp__") || resolveGoatMcpToolId(toolName) !== null)
    return "dynamic_tool";
  const normalized = toolName.toLowerCase();
  if (normalized === "todowrite") {
    return "dynamic_tool";
  }
  if (normalized.includes("bash") || normalized.includes("shell")) {
    return "command_execution";
  }
  if (normalized.includes("edit") || normalized.includes("write") || normalized.includes("patch")) {
    return "file_change";
  }
  if (normalized.includes("web") || normalized === "codesearch" || normalized === "code_search") {
    return "web_search";
  }
  if (normalized === "read") {
    return "dynamic_tool";
  }
  if (
    normalized.includes("glob") ||
    normalized.includes("grep") ||
    normalized.includes("search") ||
    normalized.includes("lsp")
  ) {
    return "file_search";
  }
  return "dynamic_tool";
}

function recordString(input: unknown, ...keys: ReadonlyArray<string>): string | undefined {
  if (typeof input !== "object" || input === null) return undefined;
  for (const key of keys) {
    const value = (input as Record<string, unknown>)[key];
    if (typeof value === "string" && value.trim().length > 0) return value;
  }
  return undefined;
}

function recordText(input: Record<string, unknown>, ...keys: ReadonlyArray<string>) {
  for (const key of keys) {
    const value = input[key];
    if (typeof value === "string") return value;
  }
  return undefined;
}

function recordNumber(input: unknown, ...keys: ReadonlyArray<string>): number | undefined {
  if (typeof input !== "object" || input === null) return undefined;
  for (const key of keys) {
    const value = (input as Record<string, unknown>)[key];
    if (typeof value === "number" && Number.isFinite(value)) return value;
  }
  return undefined;
}

function stableJson(value: unknown): string {
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

function nativeReadOutput(output: string): string {
  const header = /^<path>[^\r\n]+<\/path>\r?\n<type>(directory|file)<\/type>\r?\n/.exec(output);
  if (header === null) return output;
  const body = output.slice(header[0].length);
  // File lines are numbered; only a closing tag on its own line ends the envelope.
  const envelope =
    header[1] === "directory"
      ? /^<entries>\r?\n([\s\S]*?)\r?\n<\/entries>(?=\r?\n|$)/.exec(body)
      : /^<content>(?:\r?\n)?([\s\S]*?)\r?\n<\/content>(?=\r?\n|$)/.exec(body);
  // OpenCode can append instructions after the envelope; keep that suffix verbatim.
  return envelope === null ? output : envelope[1] + body.slice(envelope[0].length);
}

/** OpenCode's shell tool succeeds when the command exits non-zero. */
export function openCodeCommandFailed(toolName: string, completedMetadata: unknown): boolean {
  const exitCode = recordNumber(completedMetadata, "exit", "exitCode");
  return (
    openCodeToolProjectionKind(toolName) === "command_execution" &&
    exitCode !== undefined &&
    exitCode !== 0
  );
}

export function openCodeCodeModeHtmlRenders(calls: ReadonlyArray<unknown>, mcpServerName: string) {
  const expectedTool = `${mcpServerName}.${HTML_RENDER_TOOL_NAME}`;
  return calls.flatMap((call, index) => {
    if (recordValue(call, "tool") !== expectedTool || recordValue(call, "status") !== "completed") {
      return [];
    }
    const input = recordValue(call, "input");
    return typeof input === "object" && input !== null && !Array.isArray(input)
      ? [{ index, input: input as Record<string, unknown> }]
      : [];
  });
}

export function openCodeToolTurnItem(
  base: ToolItemBase,
  tool: {
    readonly name: string;
    readonly input: Record<string, unknown>;
    readonly output: string | undefined;
    readonly fileUrls?: ReadonlyArray<string> | undefined;
    readonly completedMetadata: unknown;
  },
): OrchestrationV2TurnItem {
  const { input, output } = tool;
  switch (openCodeToolProjectionKind(tool.name)) {
    case "command_execution": {
      const exitCode = recordNumber(tool.completedMetadata, "exit", "exitCode");
      return {
        ...base,
        type: "command_execution",
        input: recordString(input, "command", "cmd") ?? stableJson(input),
        ...(output === undefined ? {} : { output }),
        ...(exitCode === undefined ? {} : { exitCode }),
      };
    }
    case "file_change": {
      const oldStr = recordText(input, "oldString", "oldText");
      const newStr = recordText(input, "newString", "content", "newText");
      const diffStr =
        recordString(tool.completedMetadata, "diff", "patch") ??
        (base.status === "failed" && output?.trim() ? output : undefined);
      return {
        ...base,
        type: "file_change",
        fileName: recordString(input, "filePath", "path", "file") ?? tool.name,
        ...(oldStr === undefined ? {} : { oldStr }),
        ...(newStr === undefined ? {} : { newStr }),
        ...(diffStr === undefined ? {} : { diffStr }),
      };
    }
    case "file_search": {
      const pattern = recordString(input, "pattern", "query", "path", "filePath");
      const searchRoot = (recordString(input, "path", "filePath") ?? pattern)?.trim();
      return {
        ...base,
        title:
          formatSearchToolLabel({ input, ...(pattern === undefined ? {} : { pattern }) }) ??
          base.title,
        type: "file_search",
        ...(pattern === undefined ? {} : { pattern }),
        ...(!output?.trim() || searchRoot === undefined
          ? {}
          : {
              results: [{ fileName: searchRoot, preview: searchPreview(output) }],
            }),
      };
    }
    case "web_search": {
      const pattern = recordString(input, "query", "url", "pattern");
      const url = recordString(input, "url")?.trim();
      return {
        ...base,
        type: "web_search",
        ...(pattern === undefined ? {} : { patterns: [pattern] }),
        ...(!output?.trim()
          ? {}
          : {
              results: [
                {
                  ...(url === undefined ? {} : { url }),
                  snippet: searchPreview(output),
                },
              ],
            }),
      };
    }
    case "dynamic_tool": {
      const readPath = recordString(input, "filePath", "path", "file");
      const cleanedOutput = openCodeToolOutputWithImages(
        tool.name === "read" && output !== undefined ? nativeReadOutput(output) : output,
        tool.fileUrls,
      );
      return {
        ...base,
        title:
          tool.name.toLowerCase() === "read" && readPath !== undefined
            ? formatReadToolLabel(readPath)
            : base.title,
        type: "dynamic_tool",
        toolName: tool.name,
        input,
        ...(cleanedOutput === undefined ? {} : { output: cleanedOutput }),
      };
    }
  }
}

export function openCodeToolStatus(part: ToolPart): {
  readonly node: OrchestrationV2ExecutionNode["status"];
  readonly item: OrchestrationV2TurnItem["status"];
} {
  switch (part.state.status) {
    case "pending":
      return { node: "pending", item: "pending" };
    case "running":
      return { node: "running", item: "running" };
    case "completed":
      return openCodeCommandFailed(part.tool, part.state.metadata)
        ? { node: "failed", item: "failed" }
        : { node: "completed", item: "completed" };
    case "error":
      return part.state.metadata?.["interrupted"] === true ||
        part.state.error === "Tool execution aborted" ||
        (part.tool === "task" && part.state.error === "Task cancelled")
        ? { node: "interrupted", item: "interrupted" }
        : { node: "failed", item: "failed" };
  }
}
