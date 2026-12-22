package si.goat.mobile.features.devtools.diff

import java.net.URI
import kotlinx.coroutines.CancellationException
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.review.ReviewCommentFormat
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_ATTACHMENTS
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.appendDraftFiles

/**
 * Puts a review comment into the thread's unsent message (RN `appendReviewCommentToDraft`, thread-draft-review.ts:17-46).
 * Nothing here talks to a host: the person reads the draft and sends it from the composer.
 */
object DiffReviewCommentDispatcher {
    private const val DRAFT_ID_PREFIX = "draft-"
    private const val BLOCK_END = "</review_comment>"
    private val LINE_RANGE_LABEL = Regex("""[+-]?\d+(?: to [+-]?(\d+))?""")

    /** What happened to a comment: [rejectedImages] did not fit into the message. */
    data class Appended(val rejectedImages: Int) {
        val notice: String
            get() = when (rejectedImages) {
                0 -> "Added to the message draft."
                1 -> "1 comment attachment was not added. $LIMIT"
                else -> "$rejectedImages comment attachments were not added. $LIMIT"
            }

        private companion object {
            const val LIMIT = "Messages can contain at most $COMPOSER_MAX_ATTACHMENTS attachments."
        }
    }

    fun appendToDraft(
        draftStore: ThreadDraftStore,
        threadKey: String,
        formattedComment: String,
        images: List<ReviewCommentImageAttachment>,
    ): Appended {
        var rejected = 0
        if (images.isNotEmpty()) ReviewPastedImageCache.noteCarrier(draftStore, threadKey)
        draftStore.mutate(threadKey) { draft ->
            val room = (COMPOSER_MAX_ATTACHMENTS - draft.attachments.size).coerceAtLeast(0)
            rejected = (images.size - room).coerceAtLeast(0)
            val text = if (draft.draftText.isBlank()) formattedComment else "${draft.draftText.trimEnd()}\n\n$formattedComment"
            draft.copy(draftText = text).appendDraftFiles(images.take(room).map { it.toComposerAttachment() })
        }
        return Appended(rejected)
    }

    /** The comments on [path] that wait in [draftText], so the diff shows exactly what the message will carry. */
    fun commentsInDraft(draftText: String, path: String): List<PrReviewCommentItem> =
        draftText.split(BLOCK_END).dropLast(1).mapIndexedNotNull { index, block ->
            val comment = ReviewCommentFormat.parse(block + BLOCK_END)?.takeIf { it.filePath == path } ?: return@mapIndexedNotNull null
            val range = LINE_RANGE_LABEL.matchEntire(comment.rangeLabel)
            val line = range?.let { it.groupValues[1].ifEmpty { it.value.trimStart('+', '-') } }?.toIntOrNull()
            PrReviewCommentItem("$DRAFT_ID_PREFIX$index", "You", comment.comment, path, line, false)
        }

    /** Whether [comment] still waits in the unsent message. */
    fun isInDraft(comment: PrReviewCommentItem): Boolean = comment.commentId.startsWith(DRAFT_ID_PREFIX)

    fun ReviewCommentImageAttachment.toComposerAttachment() = ComposerAttachment(
        id = id,
        name = filename,
        kind = AttachmentKind.IMAGE,
        sizeLabel = sizeLabel,
        uriString = uriString,
        mimeType = mimeType,
        sizeBytes = bytes.size.toLong(),
    )

    /** The pull request linked to the thread, whose viewed files and existing comments the diff viewer shows. */
    suspend fun resolveLinkedPrRef(
        coreClient: GoatCoreClient,
        environmentId: String,
        threadId: String,
    ): PullRequestRef? {
        val envId = environmentId.trim()
        val rawTid = HostScopedThreadId.parse(threadId, envId).threadId.trim()
        if (envId.isEmpty() || rawTid.isEmpty()) return null
        val linked = try {
            (coreClient.loadThreadPullRequests(envId, rawTid) as? CoreValueResult.Success)?.value.orEmpty()
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Exception) {
            return null
        }
        val valid = linked.filter { '/' in it.repository && it.number > 0 }
        val chosen = valid.firstOrNull { it.snapshot?.state == PullRequestState.OPEN } ?: valid.firstOrNull() ?: return null
        return PullRequestRef(
            environmentId = envId,
            projectId = chosen.projectId.orEmpty(),
            repository = chosen.repository,
            number = chosen.number,
            host = runCatching { URI(chosen.url).host }.getOrNull()?.takeIf { it.isNotBlank() },
        )
    }
}
