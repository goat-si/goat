import { remoteReportPreview } from "./shared/remoteReports.ts";

/** Only presentation data crosses into the chat. Never display the delivery envelope. */
export type BotInputNotice =
  /** `note` is what the answerer added to the answer. */
  | { kind: "answer"; summary: string; note?: string }
  | { kind: "closed" }
  | { kind: "update" }
  | { kind: "hidden" };

const senderNote = /^\[GOAT: (?:the agent in GOAT thread ".+"(?: on linked environment ".+")? sent this message, not the user\.|this message came through GOAT's tools, not from the user typing in this chat\.)\](?:\r?\n|$)/;
const delivery = /^Decision answered: [\s\S]*?\nDecision id: (?:decision|pending):[^\n]+\nAnswer:[ \t]*([\s\S]*?)\nAnswered by: ([^\n]+)$/;
const NOTE = "\n- note: ";
const NO_ANSWER = ": (no answer)";
/** One question and one colon: only here is it certain where the answer begins. */
const ONE_ANSWER = /^- (?:(?!: ).)+: ((?:(?!: ).)+)$/;

function preview(lines: readonly string[]): string {
  const words = lines.map((line) => line.trim()).filter(Boolean).join(" · ").replace(/\s+/g, " ");
  if (/Decision id:|Answered by:|\[GOAT:|<\/?goat_skill\b/i.test(words)) return "";
  const chars = Array.from(words);
  return chars.length > 96 ? chars.slice(0, 95).join("") + "…" : words;
}

const answerNotice = (summary: string, note: string): BotInputNotice => ({ kind: "answer", summary, ...(note ? { note } : {}) });

/**
 * The words of an answer as the host tells them to the bot (delivery_text and answers_text in
 * crates/goat2-host-ports/src/bot/asks.rs). Questions stand in lines of their own, "- question: answer", with what the
 * answerer added as the last one. Nothing says whether a line begins a question or belongs to the answer before it, so several
 * lines stay as they are. Without questions only an agent adds a note, and everything else is somebody's own words.
 */
function readAnswer(answer: string, by: string): BotInputNotice {
  const hasQuestions = answer.startsWith("\n");
  const at = hasQuestions || by !== "the person" ? answer.lastIndexOf(NOTE) : -1;
  const said = (at < 0 ? answer : answer.slice(0, at)).split("\n");
  const added = at < 0 ? "" : answer.slice(at + NOTE.length);
  const note = preview([added.replace(/\n/g, " ")]);
  if (!hasQuestions) return answerNotice(preview(said), note);
  const lines = said.filter((line) => line !== "" && !(line.startsWith("- ") && line.endsWith(NO_ANSWER)));
  // A phone sends every answer once more as a line of the text, in the same order.
  const again = added.split("\n");
  const isSaidTwice = again.length === lines.length && lines.every((line, i) => line.endsWith(": " + again[i]));
  const only = lines.length === 1 ? ONE_ANSWER.exec(lines[0] ?? "")?.[1] : undefined;
  return answerNotice(preview(only !== undefined ? [only] : lines.map((line) => line.replace(/^- /, ""))), isSaidTwice ? "" : note);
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
    return answer ? readAnswer(answer[1] ?? "", answer[2] ?? "") : answerNotice("", "");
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
  withNote: (answer: string, note: string) => string;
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
  labels: BotNoticeLabels = { answered: "Answered", update: "Update from another thread", closed: "Question closed", withNote: (answer, note) => answer + " · Note: " + note },
): string {
  if (notice.kind !== "answer") return labels[notice.kind];
  const answer = notice.summary ? `${labels.answered} · ${notice.summary}` : labels.answered;
  return notice.note ? labels.withNote(answer, notice.note) : answer;
}
