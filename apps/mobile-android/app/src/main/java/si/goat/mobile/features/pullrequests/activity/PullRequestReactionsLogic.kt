package si.goat.mobile.features.pullrequests.activity

import si.goat.mobile.features.pullrequests.data.PullRequestReaction
import si.goat.mobile.features.pullrequests.data.PullRequestReactionContent

/**
 * Pull request reaction order, labels, tooltips, signature, and optimistic pending overlay.
 *
 * Ports packages/goat2-client/src/shared/pullRequestReactions.ts:28-132.
 */
val PULL_REQUEST_REACTION_ORDER: List<PullRequestReactionContent> = listOf(
    PullRequestReactionContent.THUMBS_UP,
    PullRequestReactionContent.THUMBS_DOWN,
    PullRequestReactionContent.LAUGH,
    PullRequestReactionContent.HOORAY,
    PullRequestReactionContent.CONFUSED,
    PullRequestReactionContent.HEART,
    PullRequestReactionContent.ROCKET,
    PullRequestReactionContent.EYES,
)

fun pullRequestReactionEmoji(content: PullRequestReactionContent): String = content.emoji

fun pullRequestReactionName(content: PullRequestReactionContent): String = when (content) {
    PullRequestReactionContent.THUMBS_UP -> "thumbs up"
    PullRequestReactionContent.THUMBS_DOWN -> "thumbs down"
    PullRequestReactionContent.LAUGH -> "laugh"
    PullRequestReactionContent.HOORAY -> "hooray"
    PullRequestReactionContent.CONFUSED -> "confused"
    PullRequestReactionContent.HEART -> "heart"
    PullRequestReactionContent.ROCKET -> "rocket"
    PullRequestReactionContent.EYES -> "eyes"
}

private const val NAMED_ACTOR_LIMIT = 3

private fun joinNames(parts: List<String>): String = when (parts.size) {
    0 -> ""
    1 -> parts[0]
    2 -> "${parts[0]} and ${parts[1]}"
    else -> "${parts.dropLast(1).joinToString(", ")}, and ${parts.last()}"
}

private fun countRemainder(count: Int, named: Boolean): String = if (named) {
    "$count ${if (count == 1) "other" else "others"}"
} else {
    "$count ${if (count == 1) "person" else "people"}"
}

/** Hosts omit the viewer from actors; add You only if count has room (pullRequestReactions.ts:81-91). */
fun pullRequestReactionTooltip(reaction: PullRequestReaction): String {
    val viewerHasRoom = reaction.actors.size < reaction.count
    val names = if (reaction.viewerHasReacted && viewerHasRoom) {
        listOf("You") + reaction.actors
    } else {
        reaction.actors
    }
    val shown = names.take(minOf(NAMED_ACTOR_LIMIT, reaction.count))
    val others = maxOf(0, reaction.count - shown.size)
    val parts = buildList {
        addAll(shown)
        if (others > 0) add(countRemainder(others, shown.isNotEmpty()))
    }
    return "${joinNames(parts)} reacted with ${pullRequestReactionName(reaction.content)} emoji"
}

/** Changes whenever the host reports different reactions, so pending overlays can reset. */
fun pullRequestReactionsSignature(reactions: List<PullRequestReaction>): String =
    reactions.joinToString(" ") { "${it.content.wire}:${it.count}:${if (it.viewerHasReacted) 1 else 0}" }

/**
 * One toggle awaiting the host. Reference identity distinguishes it from a later toggle of the
 * same reaction (pullRequestReactions.ts:103-105).
 */
class PendingPullRequestReaction(val reacted: Boolean)

data class PendingReactionOverlay(
    val signature: String = "",
    val values: Map<PullRequestReactionContent, PendingPullRequestReaction> = emptyMap(),
)

/** Applies optimistic pending reactions in canonical order (pullRequestReactions.ts:107-129). */
fun applyPendingPullRequestReactions(
    reactions: List<PullRequestReaction>,
    pending: Map<PullRequestReactionContent, PendingPullRequestReaction>,
): List<PullRequestReaction> {
    if (pending.isEmpty()) return reactions
    val byContent = reactions.associateByTo(LinkedHashMap()) { it.content }
    for ((content, entry) in pending) {
        val current = byContent[content]
        if (current == null) {
            if (entry.reacted) {
                byContent[content] = PullRequestReaction(
                    content = content,
                    count = 1,
                    actors = emptyList(),
                    viewerHasReacted = true,
                )
            }
            continue
        }
        if (current.viewerHasReacted == entry.reacted) continue
        val count = current.count + if (entry.reacted) 1 else -1
        if (count <= 0) {
            byContent.remove(content)
        } else {
            byContent[content] = current.copy(count = count, viewerHasReacted = entry.reacted)
        }
    }
    return PULL_REQUEST_REACTION_ORDER.mapNotNull { byContent[it] }
}
