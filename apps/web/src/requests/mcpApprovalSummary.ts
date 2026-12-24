export type ApprovalNameCategory = "delete" | "run" | "send" | "change" | "read" | "unknown";
export interface McpApprovalSummary { app: string; tool: string; category: ApprovalNameCategory }

function clean(value: string): string {
  const text = value.replace(/[\u0000-\u001f\u007f-\u009f\u034f\p{Cf}]/gu, "").replace(/\s+/g, " ").trim();
  const shortened = text.slice(0, 60);
  return /[\ud800-\udbff]$/.test(shortened) ? shortened.slice(0, -1) : shortened;
}

export function mcpApprovalSummary(kind: string, detail?: string | null, reason?: string | null, appName?: string | null): McpApprovalSummary | null {
  if (kind !== "permission" && kind !== "mcp-elicitation") return null;
  const text = `${detail ?? ""}\n${reason ?? ""}`.replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f\u034f\p{Cf}]/gu, "");
  const named = /mcp__([^\s:]+?)__([^\s:]+)/i.exec(text);
  const quoted = /(?:use|tool)\s+["“']([^"”']+)["”']/i.exec(text);
  const allow = /allow\s+.+?\s+to use\s+([^?\n]+)\?/i.exec(text);
  const app = clean(appName || named?.[1] || "");
  const rawTool = named?.[2] ?? quoted?.[1] ?? (clean(allow?.[1] ?? "").toLowerCase() !== app.toLowerCase() ? allow?.[1] : "");
  const tool = clean((rawTool ?? "").replace(/[_]+/g, " "));
  if (!app || !tool) return null;
  const words = tool.toLowerCase();
  const category: ApprovalNameCategory = /delet|remov|eras|destroy|purge/.test(words) ? "delete"
    : /\b(run|execut|launch|shell|command|script)/.test(words) ? "run"
      : /\b(send|post|publish|email|message|transmit)/.test(words) ? "send"
        : /\b(creat|add|updat|edit|writ|chang|set|modif|save)/.test(words) ? "change"
          : /\b(read|search|find|list|fetch|get|look|query)/.test(words) ? "read" : "unknown";
  return { app, tool, category };
}
