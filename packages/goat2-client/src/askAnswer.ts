// The quiet record of an answer (docs/structure/70): the bot transcript (store.ts) and the thread timeline
// (v1 seam projectThread.ts) both write "Asked: <summary> · <answer>". Types only, so the v1 seam can import it.
import type { RequestOpened } from "@goat2/contracts-rs";
import type { LineOf } from "./wire.ts";

/** What stands between an answer and what the answerer added to it, as the host writes it into the text of an answer. */
export const ASK_ANSWER_NOTE = "\n- note: ";

/** An answer as text, "" for none. An agent may answer with a number, true or false, or an object of its own. */
function answerWords(answer: unknown): string {
  if (answer === null || answer === undefined) return "";
  if (typeof answer === "string") return answer.trim();
  if (Array.isArray(answer)) return answer.map(answerWords).filter((words) => words !== "").join(", ");
  if (typeof answer !== "object") return String(answer);
  if ("answers" in answer) return answerWords(answer.answers);
  return Object.keys(answer).length > 0 ? JSON.stringify(answer) : "";
}

/** An agent's own question that is only its summary: nobody was given a question id to answer by. */
const asksWithoutQuestions = (r: RequestOpened | undefined) =>
  r !== undefined && r.origin === "agent" && r.kind === "question" && !r.itemId && !r.item;

/** Clients put several answers together with commas, spaces or lines. */
const plain = (words: string) => words.replace(/[\s,]+/g, " ").trim().toLowerCase();

/** What `text` adds to an answer that is already `said`, in one of these ways. A phone may only say it once more. */
function noteIn(text: string, said: readonly string[]): string {
  const parts = text.split(ASK_ANSWER_NOTE);
  for (const words of said) {
    // The answer itself can hold the mark.
    const count = words.split(ASK_ANSWER_NOTE).length;
    if (plain(parts.slice(0, count).join(ASK_ANSWER_NOTE)) === plain(words)) return parts.slice(count).join(ASK_ANSWER_NOTE).trim();
  }
  return text;
}

const answeredWith = (words: string, note: string) => (words ? "Answered: " + words : "Answered") + (note ? ASK_ANSWER_NOTE + note : "");

/** The transcript's record of an answer: the chosen option or text, or what the person did with an approval. */
export function askAnswer(opened: RequestOpened | undefined, resolved: LineOf<"request.resolved">): string {
  const isQuestion = opened?.kind === "question" || opened?.kind === "decision";
  switch (resolved.outcome) {
    case "accept": return "Approved";
    case "acceptForSession": return "Approved for this session";
    case "acceptAlways": return "Always allowed";
    case "decline": return "Declined";
    // No client sends a text with it. The host does when it closes the question itself: its run ended, the engine closed it
    // or the host restarted (HOST_CLOSES in crates/goat2-host-ports/src/bot/decisions.rs). Nobody dismissed it then.
    case "cancel": return isQuestion && resolved.text?.trim() ? "Question closed" : "Dismissed";
    case "expired": return isQuestion ? "Expired" : "Closed";
    case "withdrawn": return isQuestion ? "Withdrawn" : "Closed";
    case "resend": return "Resent";
    case "dropped": return "Dropped";
    case "decided": {
      const label = opened?.options?.find((o) => o.id === resolved.optionId)?.label ?? resolved.optionId;
      const text = resolved.text?.trim() ?? "";
      return answeredWith(label ?? "", noteIn(text, [label ?? "", resolved.optionId ?? ""]));
    }
    case "answered": {
      const text = resolved.text?.trim() ?? "";
      const answers = Object.entries(resolved.answers ?? {}).map(([name, answer]) => [name, answerWords(answer)] as const).filter(([, words]) => words !== "");
      const words = answers.map(([, answer]) => answer).join(", ");
      const summaryOnly = asksWithoutQuestions(opened);
      // Without an answer the text is one in own words. Beside questions with ids it is a reason, also when none was answered.
      if (words === "") return resolved.answers && !summaryOnly ? answeredWith("", text) : answeredWith(text, "");
      // No question explains several answers, so they keep their names. One alone goes without: phones name it by the request.
      const shown = summaryOnly && answers.length > 1 ? answers.map(([name, answer]) => name + ": " + answer).join(", ") : words;
      return answeredWith(shown, noteIn(text, [shown, words]));
    }
    default:
      // An outcome from a newer host (contracts read it as an open string): record it neutrally, never as approved.
      return isQuestion ? "Question closed" : "Closed";
  }
}
