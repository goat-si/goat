// GOAT 2 seam (lane goat2_pr_presentation_parity S3): a bot home task row's pull requests as GOAT 1's work rows show them
// (v1 apps/web/src/components/goatBot/GoatBotHomeWork.tsx:574 renders GoatBotPullRequestChips under the row's status line;
// the chips and their rules are the lifted GoatBotPullRequestChips.tsx + client-runtime goatBot/pullRequestChips.ts
// @916b5ccc1b2: at most two chips, state glyph + "#N" + state word, "repo#N" when they span repositories, "+N more").
// The row is read from the host's ThreadCard.pullRequests (wire only, goat2_pr_card_state) the way v1's
// botWorkerPullRequests (pullRequestChips.ts) reads a worker's shell links: at most CHANNEL_BOT_ROW_PULL_REQUESTS rows,
// the rest counted; a state this client does not know is left out, which the chip reads as "state unknown".
// A host that does not send pullRequests yet shows no chips.
import { CHANNEL_BOT_ROW_PULL_REQUESTS } from "@goat/contracts";
import { goatBotRowPullRequests } from "@goat/client-runtime/goatBot";
import { GoatBotPullRequestChips } from "../../../components/goatBot/GoatBotPullRequestChips.tsx";
import "../../../index.css";
import "../../v1-entry.css";
import { V1I18n } from "../i18n.tsx";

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

/** What the chips say to a screen reader, for the row control's own name (the row button sets an explicit aria-label,
 * which hides the chips' sr-only names; v1's row takes its name from its text, GoatBotHomeWork.tsx:489-506). */
export function botTaskPullRequestsSpokenLabel(pullRequests: ReadonlyArray<BotTaskCardPullRequest> | null | undefined): string | null {
  if (!pullRequests || pullRequests.length === 0) return null;
  const { chips, more } = goatBotRowPullRequests(botTaskPullRequestRow(pullRequests), VISIBLE_PULL_REQUESTS);
  const parts = chips.map((chip) => chip.accessibleName);
  if (more > 0) parts.push(more === 1 ? "1 more pull request" : `${more} more pull requests`);
  return parts.length > 0 ? parts.join(", ") : null;
}

export function BotTaskPullRequestChips(props: {
  readonly pullRequests: ReadonlyArray<BotTaskCardPullRequest> | null | undefined;
}) {
  if (!props.pullRequests || props.pullRequests.length === 0) return null;
  // An inline v1 boundary (V1Boundary renders a div, which may not sit inside the row's button): v1 tokens and i18n.
  return (
    <span data-v1="" data-task-pull-requests="" style={{ display: "contents" }}>
      <V1I18n>
        <GoatBotPullRequestChips row={botTaskPullRequestRow(props.pullRequests)} />
      </V1I18n>
    </span>
  );
}
