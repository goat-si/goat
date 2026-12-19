package si.goat.mobile.features.pullrequests.detail

import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PullRequestCheck
import si.goat.mobile.features.pullrequests.data.PullRequestCheckStatus
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestLinkedThread
import si.goat.mobile.features.pullrequests.data.PullRequestMergeability
import si.goat.mobile.features.pullrequests.data.PullRequestReaction
import si.goat.mobile.features.pullrequests.data.PullRequestReactionContent
import si.goat.mobile.features.pullrequests.data.PullRequestStack
import si.goat.mobile.features.pullrequests.data.PullRequestState
import si.goat.mobile.features.pullrequests.ui.PullRequestMenuItem

/** Agent tasks inside a PR detail screen (RN pullRequestAgentTasks.ts:8). */
enum class PullRequestAgentTask(val wire: String) {
    ASK("ask"),
    EXPLAIN("explain"),
    FEEDBACK("feedback"),
    CONFLICTS("conflicts"),
    WATCH("watch"),
}

data class PullRequestAgentActionItem(
    val task: PullRequestAgentTask,
    val title: String,
    val disabled: Boolean,
)

/**
 * Pure logic port of RN `features/pull-requests/pullRequestAgentTasks.ts` and
 * `features/pull-requests/usePullRequestAgentActions.ts`.
 * Audit U5-18: there is no watch toggle; "Watch <shortLabel>" is an agent task.
 */
object PullRequestAgentLogic {
    /** pullRequestAgentThread (pullRequestAgentTasks.ts:10-17). */
    fun defaultThread(
        threads: List<PullRequestLinkedThread>,
        threadId: String? = null,
    ): PullRequestLinkedThread? {
        if (threadId != null) return threads.firstOrNull { it.id == threadId }
        val only = threads.singleOrNull() ?: return null
        return only.takeIf { !it.settled && it.archivedAt == null }
    }

    /** chooseThread rule (usePullRequestAgentActions.ts:31-32). */
    /**
     * Whether [task] has somewhere to go: a new thread that can open, or a linked thread the chooser enables for it
     * (any thread for Ask; one that is not archived for the others, pullRequestAgentTasks.ts:29-37).
     */
    fun hasDestination(threads: List<PullRequestLinkedThread>, task: PullRequestAgentTask, canAskInNewThread: Boolean): Boolean =
        canAskInNewThread || threads.any { task == PullRequestAgentTask.ASK || it.archivedAt == null }

    fun needsThreadChooser(threads: List<PullRequestLinkedThread>): Boolean =
        threads.size > 1 || threads.any { it.settled || it.archivedAt != null }

    /**
     * pullRequestAgentThreadActions (pullRequestAgentTasks.ts:19-46) flattened for Android's single submenu
     * level (`Settled: <title>`, usePullRequestAgentActions.ts:40-48).
     */
    fun androidThreadMenuItems(
        threads: List<PullRequestLinkedThread>,
        task: PullRequestAgentTask,
        canAsk: Boolean,
    ): List<PullRequestMenuItem> {
        val active = mutableListOf<PullRequestMenuItem>()
        val settled = mutableListOf<PullRequestMenuItem>()
        for (thread in threads) {
            val subtitle = when {
                thread.archivedAt != null -> "Archived thread"
                thread.settled -> "Settled thread"
                else -> "Continue thread"
            }
            val enabled = task == PullRequestAgentTask.ASK || thread.archivedAt == null
            val item = PullRequestMenuItem(
                id = "${task.wire}:${thread.id}",
                title = if (thread.settled) "Settled: ${thread.title}" else thread.title,
                subtitle = subtitle,
                enabled = enabled,
            )
            if (thread.settled) settled.add(item) else active.add(item)
        }
        return buildList {
            if (canAsk) {
                add(PullRequestMenuItem(id = "${task.wire}:new", title = "Start a new thread"))
            }
            addAll(active)
            addAll(settled)
        }
    }

    /** pullRequestAgentPrompt (pullRequestAgentTasks.ts:48-65). */
    fun prompt(task: PullRequestAgentTask, terminology: ChangeRequestTerminology): String {
        val shortLabel = terminology.shortLabel
        val singular = terminology.singular
        return when (task) {
            PullRequestAgentTask.ASK -> ""
            PullRequestAgentTask.EXPLAIN ->
                "Explain this $singular. Read the diff and walk through its purpose, the changes, the risks, and what I should read closely before approving. Do not change any code."
            PullRequestAgentTask.FEEDBACK ->
                "Address the actionable feedback and failing checks on this $singular. Fetch the latest review threads and check results, skip resolved feedback, and verify each finding before changing code. First confirm this thread is on the $shortLabel's branch; if it isn't, prepare the $shortLabel in its own worktree. Keep the fixes focused and run the relevant checks."
            PullRequestAgentTask.CONFLICTS ->
                "Resolve this $singular's conflicts with its base branch. First confirm this thread is on the $shortLabel's branch; if it isn't, prepare the $shortLabel in its own worktree. Bring it up to date using this repository's convention, preserve the intent of both sides, and run the relevant checks before pushing."
            PullRequestAgentTask.WATCH ->
                "Watch this $singular for check results, new feedback, and conflicts using GOAT's pull request watch. End the turn once the watch is armed. When it wakes you, assess what changed and report what needs attention."
        }
    }

    /** pullRequestAgentActions (pullRequestAgentTasks.ts:67-97). */
    fun actions(pr: PullRequestDetail, canWatch: Boolean): List<PullRequestAgentActionItem> {
        val shortLabel = ChangeRequestTerminology.forProvider(pr.provider).shortLabel
        val isOpen = pr.state == PullRequestState.OPEN
        return listOf(
            PullRequestAgentActionItem(PullRequestAgentTask.ASK, "Ask a question", disabled = false),
            PullRequestAgentActionItem(PullRequestAgentTask.EXPLAIN, "Explain this $shortLabel", disabled = false),
            PullRequestAgentActionItem(PullRequestAgentTask.FEEDBACK, "Address feedback", disabled = !isOpen),
            PullRequestAgentActionItem(
                PullRequestAgentTask.CONFLICTS,
                "Resolve conflicts",
                disabled = !isOpen || pr.mergeability != PullRequestMergeability.CONFLICTING,
            ),
            PullRequestAgentActionItem(
                PullRequestAgentTask.WATCH,
                "Watch $shortLabel",
                disabled = !isOpen || !canWatch,
            ),
        )
    }

    /** appendPullRequestAgentPrompt (pullRequestAgentTasks.ts:99-116). */
    fun appendPrompt(
        text: String,
        task: PullRequestAgentTask,
        terminology: ChangeRequestTerminology,
        previousPrompt: String? = null,
    ): String {
        val promptText = prompt(task, terminology)
        val kept = when {
            previousPrompt.isNullOrEmpty() -> text
            text == previousPrompt -> ""
            text.trimEnd().endsWith("\n\n$previousPrompt") ->
                text.trimEnd().dropLast(previousPrompt.length + 2)
            else -> text
        }
        if (promptText.isEmpty() || kept.trimEnd().endsWith(promptText)) return kept
        return if (kept.trim().isNotEmpty()) "${kept.trimEnd()}\n\n$promptText" else promptText
    }
}

data class PullRequestStackHead(val number: Int, val headSha: String)

data class PullRequestStackMergeScope(
    val position: Int,
    val layers: List<PullRequestStack.Layer>,
    val heads: List<PullRequestStackHead>,
    val reason: String?,
)

/**
 * Pure logic port of RN `features/pull-requests/pullRequestStack.ts`.
 */
object PullRequestStackLogic {
    /** pullRequestStackMerge (pullRequestStack.ts:4-28). */
    fun mergeScope(
        stack: PullRequestStack,
        number: Int,
        terminology: ChangeRequestTerminology,
    ): PullRequestStackMergeScope {
        val index = stack.layers.indexOfFirst { it.number == number }
        val layers = if (index < 0) {
            emptyList()
        } else {
            stack.layers.take(index + 1).filter { it.state != PullRequestState.MERGED }
        }
        val heads = layers.mapNotNull { layer -> layer.headSha?.let { PullRequestStackHead(layer.number, it) } }
        val reason = when {
            index < 0 -> "This ${terminology.singular} is no longer in the stack. Refresh it."
            stack.layers[index].state != PullRequestState.OPEN || layers.isEmpty() ->
                "There are no open layers to merge through this ${terminology.singular}."
            layers.any { it.state != PullRequestState.OPEN } ->
                "Reopen the closed layers before merging this stack."
            layers.any { it.isDraft } ->
                "Mark every layer being merged ready for review."
            heads.size != layers.size ->
                "Refresh the stack to load its latest revisions before merging."
            else -> null
        }
        return PullRequestStackMergeScope(
            position = index + 1,
            layers = layers,
            heads = heads,
            reason = reason,
        )
    }

    /** singlePullRequestMergeAllowed (pullRequestStack.ts:78-84). */
    fun singleMergeAllowed(supportsStackActions: Boolean, hasStack: Boolean, isFresh: Boolean): Boolean =
        !supportsStackActions || (!hasStack && isFresh)
}

/**
 * Pure logic port of `packages/goat2-client/src/shared/pullRequestChecks.ts` and
 * `features/pull-requests/usePullRequestLiveChecks.ts`.
 */
object PullRequestChecksLogic {
    const val ACTIVE_POLL_MS = 45_000L
    const val SETTLED_POLL_MS = 60_000L

    /** pullRequestChecksRefreshIntervalMs (pullRequestChecks.ts:31-38). */
    fun refreshIntervalMs(checks: List<PullRequestCheck>): Long =
        if (checks.isEmpty() ||
            checks.any { it.status == PullRequestCheckStatus.PENDING || it.status == PullRequestCheckStatus.ACTION_REQUIRED }
        ) {
            ACTIVE_POLL_MS
        } else {
            SETTLED_POLL_MS
        }

    /** Priority sort order (PullRequestStatusRows.tsx:48-56). */
    fun sortPriority(status: PullRequestCheckStatus): Int = when (status) {
        PullRequestCheckStatus.FAILURE -> 0
        PullRequestCheckStatus.ACTION_REQUIRED -> 1
        PullRequestCheckStatus.PENDING -> 2
        PullRequestCheckStatus.CANCELLED -> 3
        PullRequestCheckStatus.NEUTRAL -> 4
        PullRequestCheckStatus.SKIPPED -> 5
        PullRequestCheckStatus.SUCCESS -> 6
    }

    /** resolvePullRequestDetailChecks (pullRequestChecks.ts:8-28). */
    fun mergeChecks(detail: PullRequestDetail?, checks: List<PullRequestCheck>?): PullRequestDetail? {
        if (detail == null || checks == null) return detail
        return detail.copy(checks = checks)
    }
}

/**
 * Pure logic port of `packages/goat2-client/src/shared/pullRequestReactions.ts`.
 */
object PullRequestReactionsLogic {
    private const val NAMED_ACTOR_LIMIT = 3

    val ORDER: List<PullRequestReactionContent> = PullRequestReactionContent.entries.toList()

    fun name(content: PullRequestReactionContent): String = when (content) {
        PullRequestReactionContent.THUMBS_UP -> "thumbs up"
        PullRequestReactionContent.THUMBS_DOWN -> "thumbs down"
        PullRequestReactionContent.LAUGH -> "laugh"
        PullRequestReactionContent.HOORAY -> "hooray"
        PullRequestReactionContent.CONFUSED -> "confused"
        PullRequestReactionContent.HEART -> "heart"
        PullRequestReactionContent.ROCKET -> "rocket"
        PullRequestReactionContent.EYES -> "eyes"
    }

    fun tooltip(reaction: PullRequestReaction): String {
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
            if (others > 0) {
                add(
                    if (shown.isNotEmpty()) {
                        "$others ${if (others == 1) "other" else "others"}"
                    } else {
                        "$others ${if (others == 1) "person" else "people"}"
                    },
                )
            }
        }
        val joined = when (parts.size) {
            0 -> ""
            1 -> parts[0]
            2 -> "${parts[0]} and ${parts[1]}"
            else -> "${parts.dropLast(1).joinToString(", ")}, and ${parts.last()}"
        }
        return "$joined reacted with ${name(reaction.content)} emoji"
    }

    fun signature(reactions: List<PullRequestReaction>): String =
        reactions.joinToString(" ") { "${it.content.wire}:${it.count}:${if (it.viewerHasReacted) 1 else 0}" }

    fun applyPending(
        reactions: List<PullRequestReaction>,
        pending: Map<PullRequestReactionContent, Boolean>,
    ): List<PullRequestReaction> {
        if (pending.isEmpty()) return reactions
        val byContent = reactions.associateBy { it.content }.toMutableMap()
        for ((content, reacted) in pending) {
            val current = byContent[content]
            if (current == null) {
                if (reacted) {
                    byContent[content] = PullRequestReaction(content, count = 1, actors = emptyList(), viewerHasReacted = true)
                }
                continue
            }
            if (current.viewerHasReacted == reacted) continue
            val count = current.count + if (reacted) 1 else -1
            if (count <= 0) {
                byContent.remove(content)
            } else {
                byContent[content] = current.copy(count = count, viewerHasReacted = reacted)
            }
        }
        return ORDER.mapNotNull { byContent[it] }
    }
}

/**
 * Pure logic port of `packages/goat2-client/src/shared/pullRequestEditing.ts` for optimistic
 * maintainer-edits and description checkbox saves (`usePullRequestMaintainerEdits.ts`,
 * `usePullRequestDescription.ts`).
 */
data class MaintainerEditsChoice(val key: String, val readVersion: Int, val value: Boolean)

data class DescriptionDraft(
    val key: String,
    val readVersion: Int,
    val body: String?,
    val saves: Int,
)

object PullRequestEditingLogic {
    fun maintainerEditsInForce(
        choice: MaintainerEditsChoice?,
        key: String,
        readVersion: Int,
        saving: Boolean,
    ): MaintainerEditsChoice? {
        if (choice == null || choice.key != key) return null
        if (saving) return if (choice.readVersion == readVersion) choice else choice.copy(readVersion = readVersion)
        return if (choice.readVersion == readVersion) choice else null
    }

    fun descriptionDraftInForce(
        draft: DescriptionDraft?,
        key: String,
        readVersion: Int,
    ): DescriptionDraft? {
        if (draft == null || draft.key != key) return null
        if (draft.saves > 0) return if (draft.readVersion == readVersion) draft else draft.copy(readVersion = readVersion)
        return if (draft.readVersion == readVersion) draft else null
    }

    fun startDescriptionSave(
        draft: DescriptionDraft?,
        key: String,
        readVersion: Int,
        body: String,
    ): DescriptionDraft {
        val saves = if (draft?.key == key) draft.saves else 0
        return DescriptionDraft(key = key, readVersion = readVersion, body = body, saves = saves + 1)
    }

    fun settleDescriptionSave(
        draft: DescriptionDraft?,
        key: String,
        saved: Boolean,
    ): DescriptionDraft? {
        if (draft == null || draft.key != key || draft.saves == 0) return draft
        val saves = draft.saves - 1
        return draft.copy(saves = saves, body = if (saved || saves > 0) draft.body else null)
    }
}
