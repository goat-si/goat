package si.goat.mobile.preview

import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadRequestCalls
import si.goat.mobile.features.threads.openQuestions

internal class PreviewThreadRequests(
    private val requests: PreviewThreadStore,
    private val answered: (String, String, String) -> Unit,
) : ThreadRequestCalls {
    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision): CoreActionResult {
        val result = requests.respondToApproval(threadId, requestId, decision)
        if (result is CoreActionResult.Accepted) answered(requestId, threadId, if (decision == ProviderApprovalDecision.ACCEPT || decision == ProviderApprovalDecision.ACCEPT_FOR_SESSION) "Approved" else "Denied")
        return result
    }

    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>): CoreActionResult {
        val result = requests.submitUserInput(threadId, requestId, answers, false)
        if (result is CoreActionResult.Accepted) answered(requestId, threadId, "Answered")
        return result
    }

    override suspend fun dismissUserInput(threadId: String, requestId: String): CoreActionResult {
        val result = requests.submitUserInput(threadId, requestId, null, true)
        if (result is CoreActionResult.Accepted) answered(requestId, threadId, "Dismissed")
        return result
    }


    override suspend fun submitUserInputWithAttachments(
        threadId: String,
        requestId: String,
        answers: Map<String, List<String>>,
        attachmentsByQuestionId: Map<String, List<ComposerAttachment>>,
    ): CoreActionResult {
        val result = requests.submitUserInput(threadId, requestId, answers, false, attachmentsByQuestionId)
        if (result is CoreActionResult.Accepted) answered(requestId, threadId, "Answered")
        return result
    }

    override suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean) =
        respondToApproval(threadId, approvalId, if (approve) ProviderApprovalDecision.ACCEPT else ProviderApprovalDecision.DECLINE)

    override suspend fun answerInlineAsk(
        threadId: String,
        askId: String,
        answer: String,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult {
        val question = requests.observeThread(threadId).value?.openQuestions()
            ?.singleOrNull { it.requestId == askId }?.questions?.singleOrNull()
            ?: return CoreActionResult.Rejected("Question no longer open.")
        val values = answer.trim().takeIf { it.isNotEmpty() }?.let { listOf(it) }.orEmpty()
        return submitUserInputWithAttachments(threadId, askId, mapOf(question.id to values), mapOf(question.id to attachments))
    }

    override suspend fun dismissInlineAsk(threadId: String, askId: String) = dismissUserInput(threadId, askId)
}

internal suspend fun PreviewGoatCoreClient.forkPreviewMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> {
    val source = observeThread(threadId).value ?: return CoreActionResult.Rejected("Thread not found.") to null
    val index = source.items.indexOfFirst { it.id == messageId }
    if (index < 0) return CoreActionResult.Rejected("Message not found.") to null
    val sourceFeed = source.feed
    val forkFeed = sourceFeed?.let { feed ->
        val feedIndex = feed.entries.indexOfFirst { entry -> entry is ThreadFeedSourceEntry.Message && entry.message.item.id == messageId }
        if (feedIndex < 0) return CoreActionResult.Rejected("Message not found in feed.") to null
        feed.copy(entries = feed.entries.take(feedIndex + 1), latestRun = null, activeWorkStartedAt = null, runlessWorkActive = false)
    }
    val (result, id) = createThread(source.title, null)
    if (result !is CoreActionResult.Accepted || id == null) return result to id
    threadStore.putThread(id, source.copy(threadId = id, items = source.items.drop(index), feed = forkFeed, pendingApprovals = emptyList(), pendingUserInputs = emptyList(), outbox = emptyList(), isStreaming = false, hasMoreHistory = false))
    return result to id
}
