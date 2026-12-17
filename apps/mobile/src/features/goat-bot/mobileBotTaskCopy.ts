import type { GoatBotRowPullRequestChip } from "@goat2/client-runtime/goatBot";
import type { ChannelTaskStatus } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";

/**
 * The words of a bot task row in the person's language. The shared readers (presentTaskStatus,
 * goatBotTaskWait, goatBotRowTime, goatBotRowPullRequests) answer in English for every client; the
 * phone maps each of their finite answers to a catalog string here, so a Korean Home never shows
 * "Done · 1h · Chore". Text the readers add later passes through unchanged until it is mapped.
 */

/** A task's status; one a person marked done reads as done whatever its run says. */
export function localizedTaskStatus(status: ChannelTaskStatus, done: boolean, gt: SafeGTFn): string {
  switch (done ? "completed" : status) {
    case "received":
      return gt("Received");
    case "dispatching":
      return gt("Starting");
    case "running":
      return gt("Working");
    case "waiting_input":
      return gt("Needs your input");
    case "completed":
      return gt("Done");
    case "failed":
      return gt("Failed");
    case "cancelled":
      return gt("Cancelled");
  }
}

/** A task card's status label (presentTaskStatus's English label), for cards that carry no status. */
export function localizedTaskStatusLabel(label: string, gt: SafeGTFn): string {
  switch (label) {
    case "Received":
      return gt("Received");
    case "Starting":
      return gt("Starting");
    case "Working":
      return gt("Working");
    case "Needs your input":
      return gt("Needs your input");
    case "Done":
      return gt("Done");
    case "Failed":
      return gt("Failed");
    case "Cancelled":
      return gt("Cancelled");
    default:
      return label;
  }
}

/** What a task waits on the person for (goatBotTaskWait's answers). */
export function localizedTaskWait(text: string, gt: SafeGTFn): string {
  switch (text) {
    case "Waiting for your approval":
      return gt("Waiting for your approval");
    case "Waiting for your answer":
      return gt("Waiting for your answer");
    case "Waiting for you to sign in":
      return gt("Waiting for you to sign in");
    case "Paused on a usage limit":
      return gt("Paused on a usage limit");
    case "Waiting for you":
      return gt("Waiting for you");
    default:
      return text;
  }
}

function localizedAttentionPart(part: string, gt: SafeGTFn): string {
  const counted = /^(\d+) (question|approval)s?$/.exec(part);
  if (counted?.[1] !== undefined) {
    const count = Number(counted[1]);
    return counted[2] === "question"
      ? gt("{count, plural, one {# question} other {# questions}}", { count })
      : gt("{count, plural, one {# approval} other {# approvals}}", { count });
  }
  switch (part) {
    case "Sign-in needed":
      return gt("Sign-in needed");
    case "Usage limit: resume needed":
      return gt("Usage limit: resume needed");
    case "Usage limit: resumes after reset":
      return gt("Usage limit: resumes after reset");
    case "Finished without a report":
      return gt("Finished without a report");
    default:
      return part;
  }
}

/** A task card's attention line: its parts ("2 questions · 1 approval") each in the catalog's words. */
export function localizedTaskAttention(label: string, gt: SafeGTFn): string {
  return label
    .split(" · ")
    .map((part) => localizedAttentionPart(part, gt))
    .join(" · ");
}

/**
 * A row's time from goatBotRowTime's compact form ("now", "5m", "2h", "3d"): compact for the eye
 * and in words for a screen reader. An empty or unknown form passes through.
 */
export function localizedRowTime(
  compact: string,
  gt: SafeGTFn,
): { readonly text: string; readonly spoken: string } {
  if (compact === "now")
    return { text: gt("now", { $context: "botHome.rowTime" }), spoken: gt("just now") };
  const match = /^(\d+)([mhd])$/.exec(compact);
  if (match?.[1] === undefined) return { text: compact, spoken: compact };
  const count = Number(match[1]);
  switch (match[2]) {
    case "m":
      return {
        text: gt("{count}m", { count, $context: "botHome.rowTime" }),
        spoken: gt("{count, plural, one {# minute ago} other {# minutes ago}}", { count }),
      };
    case "h":
      return {
        text: gt("{count}h", { count, $context: "botHome.rowTime" }),
        spoken: gt("{count, plural, one {# hour ago} other {# hours ago}}", { count }),
      };
    default:
      return {
        text: gt("{count}d", { count, $context: "botHome.rowTime" }),
        spoken: gt("{count, plural, one {# day ago} other {# days ago}}", { count }),
      };
  }
}

/** The kind chip of a task whose work is a coding or chore thread. */
export function localizedWorkKind(kind: "coding" | "chore", gt: SafeGTFn): string {
  return kind === "coding" ? gt("Coding") : gt("Chore");
}

export function localizedPullRequestState(
  state: GoatBotRowPullRequestChip["state"],
  gt: SafeGTFn,
): string {
  switch (state) {
    case "open":
      return gt("Open", { $context: "pullRequest.state" });
    case "merged":
      return gt("Merged");
    case "closed":
      return gt("Closed");
    case "unknown":
      return gt("State unknown");
  }
}

/** What VoiceOver calls one pull request chip: its repository and number, then its state. */
export function localizedPullRequestName(chip: GoatBotRowPullRequestChip, gt: SafeGTFn): string {
  return gt("Pull request {name}, {state}", {
    name: chip.key,
    state: localizedPullRequestState(chip.state, gt),
  });
}

/** The pull requests a row does not name, counted in words. */
export function localizedMorePullRequests(count: number, gt: SafeGTFn): string {
  return gt("{count, plural, one {# more pull request} other {# more pull requests}}", { count });
}

/** "Attempt 2" once a person has retried a task (taskAttemptLabel's answer). */
export function localizedTaskAttempt(label: string, gt: SafeGTFn): string {
  const match = /^Attempt (\d+)$/.exec(label);
  return match?.[1] === undefined ? label : gt("Attempt {count}", { count: Number(match[1]) });
}

/** A card's pull request link: "#42", or "#42 · merged", "#42 · closed", "#42 · watching". */
export function localizedPullRequestLink(label: string, gt: SafeGTFn): string {
  const [reference, detail] = label.split(" · ");
  if (reference === undefined || detail === undefined) return label;
  switch (detail) {
    case "merged":
      return `${reference} · ${gt("Merged")}`;
    case "closed":
      return `${reference} · ${gt("Closed")}`;
    case "watching":
      return `${reference} · ${gt("Watching")}`;
    default:
      return label;
  }
}
