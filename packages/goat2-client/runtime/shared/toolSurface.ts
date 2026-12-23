// Which dynamic tool calls drive the computer. @goat2/shared/toolActivity re-exports these names (P13-M1-A).

export function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

export function isJavaScriptReplTool(toolName: string | null | undefined): boolean {
  return toolName === "js" || toolName === "cua_repl.js" || toolName === "node_repl.js";
}

export const COMPUTER_USE_TOOL_SOURCE = {
  key: "computer-use",
  name: "Computer Use",
  kind: "computer",
} as const;

// Codex and ACP name a call `server.tool`; Claude, Cursor and Pi `mcp__server__tool`; OpenCode
// `server_tool`, with a digest after the server name in OpenCode 2.
const CUA_DRIVER_TOOL = /^(?:cua-driver\.|mcp__cua-driver__|cua-driver(?:-[0-9a-f]+)?_)([a-z_]+)$/u;

/** The cua-driver tool a provider's call name refers to, such as `click`. */
export function cuaDriverToolName(toolName: string | null | undefined): string | undefined {
  return toolName ? CUA_DRIVER_TOOL.exec(toolName)?.[1] : undefined;
}

export function dynamicToolSurface(toolName: string | null | undefined, input: unknown) {
  if (toolName === "cua_repl.js" || cuaDriverToolName(toolName) !== undefined) {
    return "computer" as const;
  }
  const code = asRecord(input)?.code;
  return isJavaScriptReplTool(toolName) &&
    typeof code === "string" &&
    (/\bsky\s*\./u.test(code) || /["']@oai\/sky["']/u.test(code))
    ? ("computer" as const)
    : undefined;
}
