// Seam: extends @goat/shared/goatMcpToolPresentation (lifted verbatim at
// packages/v1/shared/src/goatMcpToolPresentation.ts, used in place) with Universal Code Mode
// (`goat_run` / `goat_code_run` / `code.run`) tool recognition and presentation while preserving
// all v1 tool definitions (including `goat_screen_run` as "screen code").
import { goatCallTarget } from "@goat/contracts/agentSurface/callArguments";
import * as v1 from "../../../../../../../../packages/v1/shared/src/goatMcpToolPresentation.ts";
import {
  type GoatMcpToolDefinition,
  tool,
} from "../../../../../../../../packages/v1/shared/src/goatMcpToolDefinition.ts";
import { normalizeGoatMcpToolLabel } from "../../../../../../../../packages/v1/shared/src/goatMcpToolLabel.ts";

export * from "../../../../../../../../packages/v1/shared/src/goatMcpToolPresentation.ts";

const GOAT_MCP_SERVER_ALIASES = new Set([
  "goat",
  "goatdirect",
  "goat-direct",
  "goat_direct",
  "t3-code",
  "t3_code",
  "t3code",
]);

const CODE_RUN_TOOL_IDS = new Set(["goat_run", "goat_code_run", "code.run"]);

const CODE_RUN_CANONICAL_ALIASES: Readonly<Record<string, string>> = {
  goat_code_run: "goat_run",
  "code.run": "goat_run",
};

const GOAT_CODE_RUN_DEFINITION: GoatMcpToolDefinition = tool(
  ["Run", "Running", "Ran", "code mode"],
  "environment-update",
  "t3-code",
);

const GOAT_CODE_RUN_PRESENTATION: v1.GoatMcpToolPresentation = {
  displayName: GOAT_CODE_RUN_DEFINITION.displayName,
  logo: "t3-code",
};

export const GOAT_MCP_CANONICAL_TOOL_ALIASES: Readonly<Record<string, string>> = {
  ...v1.GOAT_MCP_CANONICAL_TOOL_ALIASES,
  ...CODE_RUN_CANONICAL_ALIASES,
};

export const GOAT_MCP_TOOL_NAMES: ReadonlySet<string> = new Set([
  ...v1.GOAT_MCP_TOOL_NAMES,
  ...CODE_RUN_TOOL_IDS,
]);

function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function matchCodeRunToolId(value: string): string | null {
  const label = normalizeGoatMcpToolLabel(value);
  if (CODE_RUN_TOOL_IDS.has(label)) return label;

  const mcpMatch = /^mcp__(?<server>.+?)__(?<tool>.+)$/i.exec(label);
  if (mcpMatch?.groups) {
    const { server, tool: parsedTool } = mcpMatch.groups;
    if (
      server !== undefined &&
      parsedTool !== undefined &&
      GOAT_MCP_SERVER_ALIASES.has(server.toLowerCase()) &&
      CODE_RUN_TOOL_IDS.has(parsedTool)
    ) {
      return parsedTool;
    }
    return null;
  }

  const namespaceMatch =
    /^(?<server>goat[-_]direct|goatdirect|goat|t3-code|t3_code|t3code)(?:[.:/]|\s*·\s*)(?<tool>.+)$/i.exec(
      label,
    );
  if (namespaceMatch?.groups) {
    const parsedTool = namespaceMatch.groups.tool;
    return parsedTool !== undefined && CODE_RUN_TOOL_IDS.has(parsedTool) ? parsedTool : null;
  }

  const prefixed =
    /^(?:mcp[-_]{1,2})?(?:goat[-_]direct|goatdirect|goat|t3[-_ ]?code)(?:__|[-_.:/ ])(?<tool>.+)$/i.exec(
      label,
    );
  const candidate = prefixed?.groups?.tool;
  if (candidate !== undefined && CODE_RUN_TOOL_IDS.has(candidate)) {
    return candidate;
  }

  if (!/^(?:goat|t3-code)-/i.test(label)) return null;
  let longest: string | null = null;
  for (const id of CODE_RUN_TOOL_IDS) {
    if (label.endsWith(`_${id}`) && id.length > (longest?.length ?? 0)) {
      longest = id;
    }
  }
  return longest;
}

export function resolveGoatMcpToolId(toolName: string | null | undefined): string | null {
  const v1Id = v1.resolveGoatMcpToolId(toolName);
  if (v1Id !== null) return v1Id;
  return toolName == null ? null : matchCodeRunToolId(toolName);
}

export function resolveGoatMcpShippedToolId(toolName: string | null | undefined): string | null {
  const v1Shipped = v1.resolveGoatMcpShippedToolId(toolName);
  if (v1Shipped !== null) return v1Shipped;
  const codeRunId = toolName == null ? null : matchCodeRunToolId(toolName);
  if (codeRunId === null) return null;
  return CODE_RUN_CANONICAL_ALIASES[codeRunId] ?? codeRunId;
}

export function resolveGoatMcpToolDefinition(
  toolName: string | null | undefined,
): GoatMcpToolDefinition | null {
  const v1Definition = v1.resolveGoatMcpToolDefinition(toolName);
  if (v1Definition !== null) return v1Definition;
  return toolName != null && matchCodeRunToolId(toolName) !== null
    ? GOAT_CODE_RUN_DEFINITION
    : null;
}

export function resolveGoatMcpToolPresentation(
  toolName: string | null | undefined,
): v1.GoatMcpToolPresentation | null {
  const definition = resolveGoatMcpToolDefinition(toolName);
  return definition === null ? null : { displayName: definition.displayName, logo: "t3-code" };
}

export function resolveGoatMcpItemCall(item: {
  readonly toolName: string | null | undefined;
  readonly input?: unknown;
}): {
  readonly toolName: string | null | undefined;
  readonly input: unknown;
  readonly definition: GoatMcpToolDefinition | null;
  readonly presentation: v1.GoatMcpToolPresentation | null;
} {
  if (resolveGoatMcpShippedToolId(item.toolName) === "goat_call") {
    const target = goatCallTarget(item.input);
    if (typeof target.path === "string" && matchCodeRunToolId(target.path) !== null) {
      return {
        toolName: "goat_run",
        input: isRecord(target.args) ? target.args : {},
        definition: GOAT_CODE_RUN_DEFINITION,
        presentation: GOAT_CODE_RUN_PRESENTATION,
      };
    }
    return v1.resolveGoatMcpItemCall(item);
  }
  if (item.toolName != null && matchCodeRunToolId(item.toolName) !== null) {
    return {
      toolName: item.toolName,
      input: item.input,
      definition: GOAT_CODE_RUN_DEFINITION,
      presentation: GOAT_CODE_RUN_PRESENTATION,
    };
  }
  return v1.resolveGoatMcpItemCall(item);
}
