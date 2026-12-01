import type { ExternalMcpServer } from "../../protocol.ts";

// Adapted from provider-opencode/src/server/goatMcpConfig.ts:1-10 at 916b5ccc1b2.
// The remote MCP entry OpenCode connects to for a thread's GOAT server.
export const goatRemoteMcpConfig = (endpoint: string, authorization: string) => ({
  type: "remote" as const,
  url: endpoint,
  headers: { Authorization: authorization },
  oauth: false as const,
});

export type OpenCodeMcpConfig =
  | {
      readonly type: "remote";
      readonly url: string;
      readonly headers: Record<string, string>;
      readonly oauth: false;
    }
  | {
      readonly type: "local";
      readonly command: string[];
      readonly environment: Record<string, string>;
    };

/**
 * Translate a host-resolved external MCP server into OpenCode's `mcp.add` config shape
 * (compatible with both `@opencode-ai/sdk/v2` and `@opencode/client`).
 */
export function externalOpenCodeMcpConfig(server: ExternalMcpServer): OpenCodeMcpConfig {
  if (server.transport === "http") {
    return {
      type: "remote",
      url: server.url,
      headers: { ...server.headers },
      oauth: false,
    };
  }
  return {
    type: "local",
    command: [server.command, ...server.args],
    environment: { ...server.env },
  };
}
