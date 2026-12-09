// Words for a pull request watch update on the phone (PrWatchEventRow); same wording as the web row
// (apps/web/src/v1/seam/components/chat/PrWatchEventRow.tsx).
import {
  freshPrWatchEvents,
  summarizePrWatchWake,
  type PrWatchEvent,
  type PrWatchStatus,
  type PrWatchWake,
} from "@goat2/client";
import type { SafeGTFn } from "../../../i18n/safeGT";

export function prWatchStatusLabel(status: PrWatchStatus, gt: SafeGTFn): string {
  switch (status) {
    case "merged":
      return gt("Merged");
    case "closed":
      return gt("Closed");
    case "stopped":
      return gt("GOAT stopped watching");
    case "checks_failed":
      return gt("Checks failed");
    case "conflict":
      return gt("Conflict");
    case "queue_removed":
      return gt("Left merge queue");
    case "rebase":
      return gt("Needs rebase");
    case "approval":
      return gt("Awaiting approval");
    case "comment":
      return gt("New comments");
    case "checks_passed":
      return gt("Checks passed");
    case "no_checks":
      return gt("No checks");
    case "other":
      return gt("Update");
  }
}

export function prWatchEventLabel(event: PrWatchEvent, gt: SafeGTFn): string {
  const count = event.count ?? 0;
  switch (event.kind) {
    case "checks_passed":
      return event.count === undefined
        ? prWatchStatusLabel("checks_passed", gt)
        : event.required
          ? gt("{count, plural, one {# required check passed} other {All # required checks passed}}", { count })
          : gt("{count, plural, one {# check passed} other {All # checks passed}}", { count });
    case "checks_failed":
      return count === 0
        ? prWatchStatusLabel("checks_failed", gt)
        : gt("{count, plural, one {# check failed} other {# checks failed}}", { count });
    case "comment":
      return gt("{count, plural, one {# new comment} other {# new comments}}", { count });
    case "approval":
      return gt(
        "{count, plural, one {# workflow run awaiting approval} other {# workflow runs awaiting approval}}",
        { count },
      );
    case "conflict":
      return gt("Conflicts with {base}", { base: event.base ?? "" });
    case "rebase":
      return gt("Needs a rebase onto {base}", { base: event.base ?? "" });
    case "queue_removed":
      return gt("Removed from the merge queue");
    case "no_checks":
      return event.count === undefined
        ? gt("No checks have reported")
        : gt(
            "{count, plural, one {No checks have reported after # minute} other {No checks have reported after # minutes}}",
            { count },
          );
    case "other":
      // An event this build does not know keeps the host's words.
      return event.text ?? prWatchStatusLabel("other", gt);
  }
}

/** The collapsed row: "PR #4856 · All 25 checks passed" or "4 PR updates · Merged #4833, #4844, #4849, #4854". */
export function prWatchSummaryLabel(wake: PrWatchWake, gt: SafeGTFn): string {
  const summary = summarizePrWatchWake(wake);
  if (summary.kind === "single") {
    const { item } = summary;
    const fresh = freshPrWatchEvents(item);
    const status =
      item.status === "merged" || item.status === "closed" || fresh.length === 0
        ? prWatchStatusLabel(item.status, gt)
        : fresh.map((event) => prWatchEventLabel(event, gt)).join(", ");
    return `${gt("PR #{number}", { number: item.number })} · ${status}`;
  }
  const groups = summary.groups.map((group) =>
    group.numbers.length > 4
      ? gt("{status} ({count})", { status: prWatchStatusLabel(group.status, gt), count: group.numbers.length })
      : gt("{status} {refs}", {
          status: prWatchStatusLabel(group.status, gt),
          refs: group.numbers.map((number) => `#${number}`).join(", "),
        }),
  );
  return `${gt("{count, plural, one {# PR update} other {# PR updates}}", { count: summary.total })} · ${groups.join(", ")}`;
}
