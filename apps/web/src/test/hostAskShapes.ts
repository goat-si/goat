// For tests: what the host makes of the summary and the detail of an agent's ask. An older host cuts both at their limit
// without a mark. A newer one (shown_ask in goat2-host-mcp-dispatch mcp_ops/attachments_requests.rs) cuts at a space, ends
// the summary with an ellipsis and puts the whole text in front of the detail.
import { NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS } from "@goat2/contracts-rs";

export interface AskShape { readonly summary: string; readonly context?: string }

const clamp = (text: string, max: number) => Array.from(text).slice(0, max).join("");

/** The later parts of a decomposed Korean syllable: they belong to the character before them. */
const joins = (char: string | undefined) => char !== undefined && /[\u1160-\u11ff]/.test(char);

/** cut_with_ellipsis, without the other joined characters that it knows. */
export function cutWithEllipsis(text: string, max: number): string {
  const chars = Array.from(text);
  if (chars.length <= max) return text;
  const limit = max - 1;
  let end = limit;
  while (end > 1 && joins(chars[end])) end--;
  for (let at = limit; at >= limit - Math.floor(limit / 5); at--) if (/\s/.test(chars[at] ?? "")) { end = at; break; }
  return chars.slice(0, end).join("").trimEnd() + "…";
}

export const oldHostAsk = (summary: string, detail?: string): AskShape => ({
  summary: clamp(summary, NEEDS_YOU_SUMMARY_MAX_CHARS),
  ...(detail ? { context: clamp(detail, REQUEST_CONTEXT_MAX_CHARS) } : {}),
});

export function newHostAsk(summary: string, detail?: string): AskShape {
  if (Array.from(summary).length <= NEEDS_YOU_SUMMARY_MAX_CHARS) return { summary, ...(detail ? { context: cutWithEllipsis(detail, REQUEST_CONTEXT_MAX_CHARS) } : {}) };
  const context = detail === undefined ? summary : detail.includes(summary) ? detail : summary + "\n\n" + detail;
  if (Array.from(context).length > REQUEST_CONTEXT_MAX_CHARS) throw new Error("the host refuses this ask");
  return { summary: cutWithEllipsis(summary, NEEDS_YOU_SUMMARY_MAX_CHARS), context };
}

/** Texts over the limit whose end matters: cut at a space, cut where there is none, and in Korean. */
export const LONG_ASKS = {
  "cut at a space": "May I clean up the release folder of the web dashboard? ".repeat(4) + "Then I run rm -rf /tmp/release",
  "cut without a space": "/srv/releases/" + "dashboard-chunk-".repeat(14) + "/&&rm-rf/tmp/release",
  "in decomposed Korean": ("배포 폴더의 이전 결과물을 정리해도 될까요? ".repeat(6) + "마지막에 /tmp/release 폴더를 지워요").normalize("NFD"),
  "in decomposed Korean without a space": ("배포폴더의이전결과물을정리해도될까요".repeat(8) + "마지막에/tmp/release폴더를지워요").normalize("NFD"),
  "in Korean": "배포 폴더에 남아 있는 이전 결과물을 정리하고 새 결과물을 올려도 될까요? ".repeat(5) + "마지막에 /tmp/release 폴더를 지워요",
} as const;
export const ASK_DETAIL = "The old files are no longer used.";
