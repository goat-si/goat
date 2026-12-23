import { remoteReportPreview } from "./shared/remoteReports.ts";

/** Only presentation data crosses into the chat. Never display the delivery envelope. */
export type BotInputNotice =
  | { kind: "answer"; summary: string }
  | { kind: "closed" }
  | { kind: "update" }
  | { kind: "hidden" };

const senderNote = /^\[GOAT: (?:the agent in GOAT thread ".+"(?: on linked environment ".+")? sent this message, not the user\.|this message came through GOAT's tools, not from the user typing in this chat\.)\](?:\r?\n|$)/;
const delivery = /^Decision answered: [\s\S]*?\nDecision id: (?:decision|pending):[^\n]+\nAnswer:[ \t]*([\s\S]*?)\nAnswered by: [^\n]+$/;

function answerSummary(answer: string): string {
  const words = answer.split("\n")
    .map((line) => line.trim().replace(/^- .*?:\s+/, ""))
    .filter(Boolean)
    .join(" · ").replace(/\s+/g, " ");
  if (/Decision id:|Answered by:|\[GOAT:|<\/?goat_skill\b/i.test(words)) return "";
  const chars = Array.from(words);
  return chars.length > 96 ? chars.slice(0, 95).join("") + "…" : words;
}

export function botInputNotice(input: {
  readonly text: string;
  readonly createdBy?: string | undefined;
  readonly senderThreadId?: string | undefined;
  readonly creationSource?: string | undefined;
}): BotInputNotice | null {
  const text = input.text.trim();
  if (text.startsWith("<remote_reports>")) return { kind: "hidden" };
  const internal = input.createdBy === "system" || input.createdBy === "agent" ||
    input.senderThreadId != null || input.creationSource === "mcp";
  if (internal && /^Decision (?:expired|withdrawn): [\s\S]*?\nDecision id: /.test(text)) return { kind: "closed" };
  if (internal && text.startsWith("Decision answered:")) {
    const answer = delivery.exec(text.replace(/\r\n/g, "\n"));
    return { kind: "answer", summary: answer ? answerSummary(answer[1] ?? "") : "" };
  }
  // Sender notes are engine-only. A person may paste the exact same text into chat.
  if (!internal && input.createdBy === "user" && input.creationSource !== "provider") return null;
  if (input.createdBy === "agent" || input.senderThreadId != null || input.creationSource === "mcp" ||
    senderNote.test(text) || (internal && /<goat_skill\b/.test(text)) ||
    (input.creationSource === "provider" && /^<goat_skill\s/.test(text))) {
    return { kind: "update" };
  }
  return null;
}

export interface BotNoticeLabels {
  answered: string;
  update: string;
  closed: string;
}

/** The longest one-line preview of a message between threads. */
export const CROSS_THREAD_PREVIEW_CHARS = 140;
const SKILL_OPEN = "<goat_skill";
const SKILL_CLOSE = "</goat_skill>";
/** A first line sits near the top; a longer lead-in is not worth reading for one line. */
const PREVIEW_SCAN_CHARS = 8_000;

/** Whether the text opens with the sender note GOAT writes for the engine in front of another agent's message. */
export function hasSenderNote(text: string): boolean {
  return senderNote.test(text.trimStart());
}

/**
 * A cross-thread message without that note. The note is text the sender could also have typed, so it never says who
 * sent the message: identity comes from the log's senderThreadId only.
 */
export function crossThreadBody(text: string): string {
  const trimmed = text.trimStart();
  const note = senderNote.exec(trimmed);
  return note ? trimmed.slice(note[0].length).trimStart() : text;
}

/** The first line of a cross-thread message as plain text, at most `maxChars` characters; "" when it has no words. */
export function crossThreadPreview(text: string, maxChars = CROSS_THREAD_PREVIEW_CHARS): string {
  let body = crossThreadBody(text).trimStart();
  // Skill instructions GOAT put in front of the sender's own words.
  while (body.startsWith(SKILL_OPEN)) {
    const close = body.indexOf(SKILL_CLOSE);
    if (close === -1) return "";
    body = body.slice(close + SKILL_CLOSE.length).trimStart();
  }
  for (const raw of body.slice(0, PREVIEW_SCAN_CHARS).split("\n")) {
    const line = raw.trim();
    if (line === "" || line.startsWith("```") || line.startsWith("---")) continue;
    const plain = remoteReportPreview(line, PREVIEW_SCAN_CHARS).trim();
    if (plain === "") continue;
    const chars = Array.from(plain);
    return chars.length > maxChars ? chars.slice(0, maxChars - 1).join("").trimEnd() + "…" : plain;
  }
  return "";
}

export function botNoticeText(
  notice: Exclude<BotInputNotice, { kind: "hidden" }>,
  labels: BotNoticeLabels = { answered: "Answered", update: "Update from another thread", closed: "Question closed" },
): string {
  if (notice.kind !== "answer") return labels[notice.kind];
  return notice.summary ? `${labels.answered} · ${notice.summary}` : labels.answered;
}
