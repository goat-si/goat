// GOAT 2 seam (lane goat2_pr_presentation_parity S3): a bot home task row's pull requests as GOAT 1's work rows show them
// (v1 apps/web/src/components/goatBot/GoatBotHomeWork.tsx:574 renders GoatBotPullRequestChips under the row's status line;
// the chips and their rules are the lifted GoatBotPullRequestChips.tsx + client-runtime goatBot/pullRequestChips.ts
// @916b5ccc1b2: at most two chips, state glyph + "#N" + state word, "repo#N" when they span repositories, "+N more").
// The row is read from the host's ThreadCard.pullRequests (wire only, goat2_pr_card_state) the way v1's
// botWorkerPullRequests (pullRequestChips.ts) reads a worker's shell links: at most CHANNEL_BOT_ROW_PULL_REQUESTS rows,
// the rest counted; a state this client does not know is left out, which the chip reads as "state unknown".
// A host that does not send pullRequests yet shows no chips.
import { CHANNEL_BOT_ROW_PULL_REQUESTS } from "@goat2/contracts";
import { goatBotRowPullRequests } from "@goat2/client/bot-pull-request-chips";
import { GoatBotPullRequestChips } from "../components/goatBot/GoatBotPullRequestChips.tsx";
import { PULL_REQUEST_STATE_PRESENTATION, PullRequestGlyph } from "../components/pullRequest/pullRequestIcons.tsx";
import "../index.css";
import "../lift-entry.css";
import { V1I18n } from "../i18n.tsx";
import { useWebT, webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/workerSteps.ts";

/** The card's pull request fields read here (GOAT 2 ThreadCardPullRequest, structurally). */
export interface BotTaskCardPullRequest {
  readonly repository: string;
  readonly number: number;
  readonly state: string;
  readonly watching?: boolean | undefined;
}

const KNOWN_STATES: ReadonlySet<string> = new Set(["open", "merged", "closed"]);

/** v1 botWorkerPullRequests over the card's pull requests: the work row's chips input. */
export function botTaskPullRequestRow(pullRequests: ReadonlyArray<BotTaskCardPullRequest> | null | undefined) {
  const all = pullRequests ?? [];
  const shown = all.slice(0, CHANNEL_BOT_ROW_PULL_REQUESTS).map((pr) => ({
    repository: pr.repository,
    number: pr.number,
    watching: pr.watching === true,
    ...(KNOWN_STATES.has(pr.state) ? { state: pr.state as "open" | "merged" | "closed" } : {}),
  }));
  return { pullRequests: shown, pullRequestsOmitted: Math.max(0, all.length - shown.length) };
}

const VISIBLE_PULL_REQUESTS = 2;

type PullRequestChip = ReturnType<typeof goatBotRowPullRequests>["chips"][number];

const SPOKEN_KEYS: Readonly<Record<PullRequestChip["state"], WebTranslationKey>> = {
  open: "workerSteps.pullRequest.open",
  merged: "workerSteps.pullRequest.merged",
  closed: "workerSteps.pullRequest.closed",
  unknown: "workerSteps.pullRequest.unknown",
};
const STATE_KEYS = {
  open: "threadPr.state.open",
  merged: "threadPr.state.merged",
  closed: "threadPr.state.closed",
} as const satisfies Readonly<Record<string, WebTranslationKey>>;

/** What the chips say to a screen reader, for the row control's own name (the row button sets an explicit aria-label,
 * which hides the chips' sr-only names; v1's row takes its name from its text, GoatBotHomeWork.tsx:489-506). */
export function botTaskPullRequestsSpokenLabel(pullRequests: ReadonlyArray<BotTaskCardPullRequest> | null | undefined, locale?: WebLocale): string | null {
  if (!pullRequests || pullRequests.length === 0) return null;
  const { chips, more } = goatBotRowPullRequests(botTaskPullRequestRow(pullRequests), VISIBLE_PULL_REQUESTS);
  const parts = chips.map((chip) => webT(SPOKEN_KEYS[chip.state], { reference: chip.key }, locale));
  if (more > 0) parts.push(more === 1 ? webT("botHome.tasks.morePullRequestOne", undefined, locale) : webT("botHome.tasks.morePullRequests", { count: more }, locale));
  return parts.length > 0 ? parts.join(", ") : null;
}

function CompactSingleLinePullRequestChips(props: {
  readonly pullRequests: ReadonlyArray<BotTaskCardPullRequest>;
}) {
  const t = useWebT();
  const { chips, more } = goatBotRowPullRequests(botTaskPullRequestRow(props.pullRequests), 1);
  const chip = chips[0];
  if (!chip) return null;
  const presentation = chip.state === "unknown" ? null : PULL_REQUEST_STATE_PRESENTATION[chip.state];
  const stateKey = chip.state === "unknown" ? null : STATE_KEYS[chip.state];
  const Icon = presentation?.Icon ?? PullRequestGlyph.pullRequest;
  const number = `#${chip.number}`;
  const repository = chip.text.slice(0, chip.text.length - number.length);
  return (
    <span className="flex min-w-0 flex-nowrap items-center gap-1.5 overflow-hidden whitespace-nowrap text-xs leading-4">
      <span
        className={`inline-flex min-w-0 items-center gap-1 ${presentation?.toneClassName ?? "text-muted-foreground"}`}
      >
        <Icon aria-hidden className="size-3 shrink-0" />
        <span aria-hidden className="inline-flex min-w-0">
          {repository === "" ? null : <span className="truncate">{repository}</span>}
          <span className="shrink-0">{number}</span>
        </span>
        {more === 0 && stateKey !== null ? (
          <span aria-hidden className="shrink-0">
            {t(stateKey)}
          </span>
        ) : null}
        <span className="sr-only">{t(SPOKEN_KEYS[chip.state], { reference: chip.key })}</span>
      </span>
      {more > 0 ? (
        <span className="shrink-0 tabular-nums text-muted-foreground" data-task-pr-more="">
          <span aria-hidden>{`+${more}`}</span>
          <span className="sr-only">
            {more === 1
              ? t("botHome.tasks.morePullRequestOne")
              : t("botHome.tasks.morePullRequests", { count: more })}
          </span>
        </span>
      ) : null}
    </span>
  );
}

export function BotTaskPullRequestChips(props: {
  readonly pullRequests: ReadonlyArray<BotTaskCardPullRequest> | null | undefined;
  /** Compact single-line inline mode for strict 2-line Bot Inspector task rows (1 PR + compact `+N`). */
  readonly compactSingleLine?: boolean | undefined;
}) {
  if (!props.pullRequests || props.pullRequests.length === 0) return null;
  // An inline v1 boundary (V1Boundary renders a div, which may not sit inside the row's button): v1 tokens and i18n.
  return (
    <span
      data-v1=""
      data-task-pull-requests=""
      {...(props.compactSingleLine ? { "data-compact-single-line": "true" } : {})}
      style={{ display: "contents" }}
    >
      <V1I18n>
        {props.compactSingleLine ? (
          <CompactSingleLinePullRequestChips pullRequests={props.pullRequests} />
        ) : (
          <GoatBotPullRequestChips row={botTaskPullRequestRow(props.pullRequests)} />
        )}
      </V1I18n>
    </span>
  );
}
