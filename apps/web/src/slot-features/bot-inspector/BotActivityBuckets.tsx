// Activity at a glance (owner 2026-12-10): one quiet line of four counts above the bot's lists (Needs you, Running, Slack,
// Done), so the person sees what waits on them and what runs without reading the chat. Each count filters the lists to what
// it counted and gives them back when pressed again (#7221). A zero count has nothing to say or to press, so it is not drawn.
import { useWebT } from "../../i18n/index.ts";
import type { BotActivityBucket, BotActivityCounts } from "../../bot-home/botActivity.ts";
import { SlackLogo } from "../../bot-home/BotChromeChips.tsx";
import "../../bot-home/botHome.css";

export function BotActivityBuckets({ counts, selected, onSelect }: {
  readonly counts: BotActivityCounts;
  /** The bucket the lists are filtered to; null shows everything. */
  readonly selected: BotActivityBucket | null;
  readonly onSelect: (bucket: BotActivityBucket | null) => void;
}) {
  const t = useWebT();
  const buckets = [
    { id: "needs_you", label: t("botHome.tasks.statusNeedsYou"), count: counts.needsYou, logo: false },
    { id: "running", label: t("botHome.tasks.statusRunning"), count: counts.running, logo: false },
    { id: "slack", label: t("botHome.activity.slack"), count: counts.slack, logo: true },
    { id: "done", label: t("botHome.tasks.statusDone"), count: counts.done, logo: false },
  ] as const;
  const shown = buckets.filter((bucket) => bucket.count > 0);
  if (shown.length === 0) return null;
  return (
    <ul className="bh-activity-buckets" data-bot-activity-buckets="" aria-label={t("botHome.activity.summaryLabel")}>
      {shown.map((bucket) => (
        <li key={bucket.id}>
          <button
            type="button"
            className="bh-activity-bucket"
            data-bot-activity-bucket={bucket.id}
            data-attention={bucket.id === "needs_you" ? "true" : undefined}
            aria-pressed={selected === bucket.id}
            onClick={() => onSelect(selected === bucket.id ? null : bucket.id)}
          >
            {bucket.logo ? <SlackLogo size={11} /> : null}
            <span>{bucket.label}</span>
            <span className="bh-tabular" data-bot-activity-count="">{bucket.count}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}
