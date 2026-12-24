export type ApprovalNameCategory = "delete" | "run" | "send" | "change" | "read" | "unknown";
/** app: who asks, as the engine names it; null when only the request's own text would say so. */
export interface McpApprovalSummary { app: string | null; tool: string; category: ApprovalNameCategory }

/** A server writes these texts, and this runs while the card renders: only the start is read. */
const READ_CHARS = 600;
const SHOWN_CHARS = 60;

const words = (list: string) => new Set(list.split(" "));
// In order of risk. A name that holds any of these says so, wherever the word stands.
const ANYWHERE: readonly (readonly [ApprovalNameCategory, ReadonlySet<string>])[] = [
  ["delete", words("delete remove erase destroy purge drop wipe clear uninstall revoke cancel truncate reset rm del unlink")],
  ["run", words("execute exec launch eval spawn deploy trigger invoke restart shutdown kill")],
  ["send", words("send publish transmit forward reply notify upload submit email")],
  ["change", words("create add update edit write change modify save replace insert move rename copy merge patch apply append install import enable disable pay buy purchase transfer")],
];
// Verbs and nouns alike ("list_posts"): they count only where a verb stands.
const AS_VERB: readonly (readonly [ApprovalNameCategory, ReadonlySet<string>])[] = [
  ["run", words("run call start stop shell command script")],
  ["send", words("post message mail comment share push")],
  ["change", words("set put assign open close approve order book schedule")],
];
const READS = words("read search find list fetch get look lookup query view show describe status check count");
const JOINS = words("and then or");

function clean(value: string): string {
  return value.replace(/[\u0000-\u001f\u007f-\u009f\u034f\p{Cf}]/gu, "").replace(/\s+/g, " ").trim();
}

function shorten(value: string): string {
  const cut = value.slice(0, SHOWN_CHARS);
  return /[\ud800-\udbff]$/.test(cut) ? cut.slice(0, -1) : cut;
}

/** "deletes", "deleted" and "deleting" are "delete". */
const forms = (word: string) => [word, ...["s", "es", "d", "ed", "ing"].filter((end) => word.endsWith(end)).flatMap((end) => {
  const stem = word.slice(0, -end.length);
  return [stem, `${stem}e`];
})];

function categoryOf(tool: string): ApprovalNameCategory {
  const parts = tool.replace(/([\p{Ll}\d])(\p{Lu})/gu, "$1 $2").toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  const verbs = parts.filter((_, at) => at === 0 || JOINS.has(parts[at - 1] ?? ""));
  const holds = (names: readonly string[], set: ReadonlySet<string>) => names.some((name) => forms(name).some((form) => set.has(form)));
  for (const kind of ["delete", "run", "send", "change"] as const) {
    if (ANYWHERE.some(([category, set]) => category === kind && holds(parts, set))) return kind;
    if (AS_VERB.some(([category, set]) => category === kind && holds(verbs, set))) return kind;
  }
  return verbs.length > 0 && verbs.every((verb) => READS.has(verb)) ? "read" : "unknown";
}

const PERMISSION = /^mcp__([^\s:]{1,80}?)__([^\s:]{1,300})(?=[\s:]|$)/;
const NAMED_TOOL = /^(?:allow .{1,120}? to (?:use|run)|.{1,120}? wants to (?:use|run))(?: the)? tool ["“]([^"“”]{1,300})["”][.?]?$/i;

/**
 * What an approval is about, from the tool's name. null when the request does not name one in a form an engine writes.
 * A server's own message never says who asks: it could name any app.
 */
export function mcpApprovalSummary(kind: string, detail?: string | null, reason?: string | null, appName?: string | null): McpApprovalSummary | null {
  if (kind !== "permission" && kind !== "mcp-elicitation") return null;
  const text = clean((detail ?? "").slice(0, READ_CHARS));
  const permission = kind === "permission" ? PERMISSION.exec(text) : null;
  const rawTool = permission?.[2] ?? NAMED_TOOL.exec(text)?.[1];
  if (rawTool === undefined) return null;
  const app = clean((appName || (permission ? permission[1] : kind === "mcp-elicitation" ? reason : null) || "").slice(0, READ_CHARS));
  const tool = shorten(clean(rawTool.replace(/_+/g, " ")));
  return tool ? { app: app ? shorten(app) : null, tool, category: categoryOf(rawTool) } : null;
}
