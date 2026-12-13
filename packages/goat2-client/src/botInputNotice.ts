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
  // Linked-agent notes predate attribution. A pasted tools note in a person's own input
  // is ordinary text, while provider echoes can contain the engine-only wrapper.
  if (!internal && input.createdBy === "user" && input.creationSource !== "provider" &&
    !text.startsWith("[GOAT: the agent in GOAT thread ")) return null;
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

export function botNoticeText(
  notice: Exclude<BotInputNotice, { kind: "hidden" }>,
  labels: BotNoticeLabels = { answered: "Answered", update: "Update from another thread", closed: "Question closed" },
): string {
  if (notice.kind !== "answer") return labels[notice.kind];
  return notice.summary ? `${labels.answered} · ${notice.summary}` : labels.answered;
}
