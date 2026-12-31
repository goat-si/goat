import { ASK_ANSWER_NOTE, askAnswer, type LineOf } from "@goat2/client";
import type { RequestOpened } from "@goat2/contracts-rs";
import { workspaceRefusalOfText } from "../workspace-transfer/workspaceRefusal.ts";
import { webT, type WebLocale, type WebTranslationKey } from "./index.ts";

// The words of @goat2/client askAnswer(): what the person did with a request.
const ANSWER_KEYS: ReadonlyMap<string, WebTranslationKey> = new Map([
  ["Approved", "ux.runtime.askAnswer.approved"],
  ["Approved for this session", "ux.runtime.askAnswer.approvedForSession"],
  ["Always allowed", "ux.runtime.askAnswer.alwaysAllowed"],
  ["Declined", "ux.runtime.askAnswer.declined"],
  ["Dismissed", "ux.runtime.askAnswer.dismissed"],
  ["Resent", "ux.runtime.askAnswer.resent"],
  ["Dropped", "ux.runtime.askAnswer.dropped"],
  ["Answered", "ux.runtime.askAnswer.answered"],
  ["Closed", "ux.runtime.askAnswer.closed"],
  ["Expired", "handoff.status.expired"],
  ["Withdrawn", "handoff.status.withdrawn"],
  ["Question closed", "botChat.questionClosed"],
]);
const ANSWERED_WITH = "Answered: ";

/** An answer record in the interface language. The chosen option, the person's own words and a note stay as they are. */
export function localizeAskAnswer(answer: string, locale?: WebLocale): string {
  const at = answer.indexOf(ASK_ANSWER_NOTE);
  if (at >= 0) {
    const note = answer.slice(at + ASK_ANSWER_NOTE.length);
    return webT("ux.runtime.askAnswer.withNote", { answer: localizeAskAnswer(answer.slice(0, at), locale), note }, locale);
  }
  const key = ANSWER_KEYS.get(answer);
  if (key !== undefined) return webT(key, undefined, locale);
  if (answer.startsWith(ANSWERED_WITH)) return webT("ux.runtime.askAnswer.answeredWith", { answer: answer.slice(ANSWERED_WITH.length) }, locale);
  return answer;
}

// One quiet line per ask (structure/70): waiting, then the resolution; answering is the dock's.
// Secret requests never surface answer payloads or free text into the timeline.
export function formatAskNotice(r: RequestOpened, resolved?: LineOf<"request.resolved">): string {
  if (r.kind === "resend" && workspaceRefusalOfText(r.context)) {
    return resolved ? localizeAskAnswer(askAnswer(r, resolved)) : webT("dock.resend.workspaceHeader");
  }
  const firstLine = (r.summary.split("\n")[0] ?? "").trim();
  if (r.kind === "secret") {
    const label = (r.secret?.label?.trim() || firstLine || webT("timeline.secretDefaultLabel")).trim();
    if (!resolved) {
      return webT("timeline.secretRequested", { label, status: webT("timeline.status.waiting") });
    }
    let status = webT("timeline.status.closed");
    if (resolved.outcome === "saved" || resolved.outcome === "accept") status = webT("timeline.status.saved");
    else if (resolved.outcome === "decline") status = webT("timeline.status.declined");
    else if (resolved.outcome === "cancel") status = webT("timeline.status.cancelled");
    else if (resolved.outcome === "expired") status = webT("timeline.status.expired");
    else if (resolved.outcome === "withdrawn") status = webT("timeline.status.withdrawn");
    return webT("timeline.secretRequested", { label, status });
  }
  if (r.kind === "handoff") {
    const title = (r.handoff?.title?.trim() || firstLine || webT("timeline.handoffDefaultTitle")).trim();
    if (!resolved) {
      return webT("timeline.handoffRequested", { title, status: webT("timeline.status.waiting") });
    }
    let status = webT("timeline.status.closed");
    if (resolved.outcome === "accept" || resolved.outcome === "answered" || resolved.outcome === "completed") {
      status = webT("timeline.status.completed");
    } else if (resolved.outcome === "decline") status = webT("timeline.status.declined");
    else if (resolved.outcome === "cancel") status = webT("timeline.status.cancelled");
    else if (resolved.outcome === "expired") status = webT("timeline.status.expired");
    else if (resolved.outcome === "withdrawn") status = webT("timeline.status.withdrawn");
    return webT("timeline.handoffRequested", { title, status });
  }
  const question = r.summary.split("\n")[0] ?? "";
  const approval = r.kind === "approval";
  if (!resolved) return webT(approval ? "ux.runtime.approvalWaiting" : "ux.runtime.askWaiting", { question });
  return webT(approval ? "ux.runtime.approvalResolved" : "ux.runtime.askResolved", { question, answer: localizeAskAnswer(askAnswer(r, resolved)) });
}
