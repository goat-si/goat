import type { PullRequestReaction, PullRequestReactionContent } from "@goat2/contracts";
import type { useWebT, WebLocale, WebTranslationKey } from "../../i18n/index";
import "../../i18n/groups/prDetail";

export const REACTION_NAME_KEYS = {
  "thumbs-up": "prDetail.reactionThumbsUp",
  "thumbs-down": "prDetail.reactionThumbsDown",
  laugh: "prDetail.reactionLaugh",
  hooray: "prDetail.reactionHooray",
  confused: "prDetail.reactionConfused",
  heart: "prDetail.reactionHeart",
  rocket: "prDetail.reactionRocket",
  eyes: "prDetail.reactionEyes",
} as const satisfies Record<PullRequestReactionContent, WebTranslationKey>;

/** Reactions nobody can change show the host's own id in English ("thumbs-up"). */
export const READ_ONLY_REACTION_NAME_KEYS = {
  ...REACTION_NAME_KEYS,
  "thumbs-up": "prDetail.reactionThumbsUpId",
  "thumbs-down": "prDetail.reactionThumbsDownId",
} as const satisfies Record<PullRequestReactionContent, WebTranslationKey>;

const NAMED_ACTOR_LIMIT = 3;

/** The shared client's pullRequestReactionTooltip in the interface language. English reads the same. */
export function reactionTooltip(reaction: PullRequestReaction, t: ReturnType<typeof useWebT>, locale: WebLocale): string {
  const viewerHasRoom = reaction.actors.length < reaction.count;
  const names = reaction.viewerHasReacted && viewerHasRoom ? [t("prDetail.reactionYou"), ...reaction.actors] : [...reaction.actors];
  const shown = names.slice(0, Math.min(NAMED_ACTOR_LIMIT, reaction.count));
  const others = Math.max(0, reaction.count - shown.length);
  const remainder = shown.length > 0
    ? t(others === 1 ? "prDetail.reactionOthersOne" : "prDetail.reactionOthersOther", { count: others })
    : t(others === 1 ? "prDetail.reactionPeopleOne" : "prDetail.reactionPeopleOther", { count: others });
  return t("prDetail.reactedWith", {
    names: new Intl.ListFormat(locale, { type: "conjunction" }).format(others > 0 ? [...shown, remainder] : shown),
    reaction: t(REACTION_NAME_KEYS[reaction.content]),
  });
}
