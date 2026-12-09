// The quiet record of an answer (docs/structure/70): the bot transcript (store.ts) and the thread timeline
// (v1 seam projectThread.ts) both write "Asked: <summary> · <answer>". Types only, so the v1 seam can import it.
import type { RequestOpened } from "@goat2/contracts-rs";
import type { LineOf } from "./wire.ts";

/** The transcript's record of an answer: the chosen option or text, or what the person did with an approval. */
export function askAnswer(opened: RequestOpened | undefined, resolved: LineOf<"request.resolved">): string {
  switch (resolved.outcome) {
    case "accept": return "Approved";
    case "acceptForSession": return "Approved for this session";
    case "acceptAlways": return "Always allowed";
    case "decline": return "Declined";
    case "cancel": return "Dismissed";
    case "resend": return "Resent";
    case "dropped": return "Dropped";
    case "decided": {
      const label = opened?.options?.find((o) => o.id === resolved.optionId)?.label ?? resolved.optionId;
      return label ? `Answered: ${label}` : "Answered";
    }
    case "answered": {
      const values = Object.values(resolved.answers ?? {}).flatMap((v) => (Array.isArray(v) ? v : [v]))
        .filter((v): v is string => typeof v === "string" && v.trim().length > 0).map((v) => v.trim());
      const text = values.length > 0 ? values.join(", ") : (resolved.text?.trim() ?? "");
      return text ? `Answered: ${text}` : "Answered";
    }
    default:
      // An outcome from a newer host (contracts read it as an open string): record it neutrally, never as approved.
      return "Closed";
  }
}
