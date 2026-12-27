package si.goat.mobile.features.threads

import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.HOST_CALL_NOT_ATTACHED

interface ThreadRequestCalls {
    /** RN `apps/mobile/src/state/use-selected-thread-requests.ts:335-525`; history: `features/threads/ThreadFeed.tsx:714-716,773-779`. */
    suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision): CoreActionResult
    /** Reads the whole text of an approval that came without its item. */
    suspend fun loadWholeApproval(threadId: String, requestId: String): CoreActionResult = CoreActionResult.Unavailable(HOST_CALL_NOT_ATTACHED)
    suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>): CoreActionResult
    suspend fun submitUserInputWithAttachments(
        threadId: String,
        requestId: String,
        answers: Map<String, List<String>>,
        attachmentsByQuestionId: Map<String, List<ComposerAttachment>>,
    ): CoreActionResult = CoreActionResult.Unavailable(HOST_CALL_NOT_ATTACHED)

    suspend fun dismissUserInput(threadId: String, requestId: String): CoreActionResult
    suspend fun respondToInlineApproval(
        threadId: String,
        approvalId: String,
        approve: Boolean,
    ): CoreActionResult

    suspend fun answerInlineAsk(
        threadId: String,
        askId: String,
        answer: String,
        attachments: List<ComposerAttachment> = emptyList(),
    ): CoreActionResult

    /** Words for a question whose thread may not be loaded. [listed] is what the Inbox knows of it. */
    suspend fun answerQuestionInWords(threadId: String, askId: String, answer: String, listed: UserInputQuestion?): CoreActionResult =
        answerInlineAsk(threadId, askId, answer)

    suspend fun dismissInlineAsk(
        threadId: String,
        askId: String,
    ): CoreActionResult =
        CoreActionResult.Unavailable("Dismissing inline questions is not attached to this runtime yet.")
}
