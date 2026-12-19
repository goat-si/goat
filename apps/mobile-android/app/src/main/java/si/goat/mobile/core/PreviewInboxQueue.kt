package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow

internal fun previewRespondInboxApproval(queue: MutableStateFlow<InboxQueueSnapshot>, ref: InboxRequestRef, decision: String): CoreActionResult =
    synchronized(queue) {
        val item = queue.value.items.find { it.id == ref.itemId }
        if (item == null || item.requestRef() != ref ||
            item.kind != InboxQueueKind.APPROVAL || !item.canOperate || item.paused ||
            item.responding || item.responseCapability != InboxResponseCapability.LIVE ||
            item.groupedApprovalOptions.none { it.decision == decision }) {
            CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
        } else {
            queue.value = queue.value.copy(items = queue.value.items.filterNot { it.id == ref.itemId })
            CoreActionResult.Accepted
        }
    }

internal fun previewAnswerInboxQuestions(queue: MutableStateFlow<InboxQueueSnapshot>, ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult =
    synchronized(queue) {
        val item = queue.value.items.find { it.id == ref.itemId }
        if (item == null || item.requestRef() != ref ||
            item.kind != InboxQueueKind.QUESTION || !item.canOperate || item.paused ||
            item.responding || item.responseCapability == InboxResponseCapability.NOT_RESUMABLE ||
            !previewAnswersValid(item, answers)) {
            CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
        } else {
            queue.value = queue.value.copy(items = queue.value.items.filterNot { it.id == ref.itemId })
            CoreActionResult.Accepted
        }
    }

/** Deterministic request fixtures for the explicit preview demo. */
internal fun previewInboxQueue(): InboxQueueSnapshot {
    val first = "host-mac-lan"
    val second = "host-cc03-ts"
    val office = "Mac Studio (Office)"
    val builder = "cc-03 (Linux Builder)"
    return InboxQueueSnapshot(items = listOf(
        InboxQueueItem("approval", InboxQueueKind.APPROVAL, first, office, "Release checks", "Run release checks",
            environmentId = first,
            requestId = "approval",
            responseCapability = InboxResponseCapability.LIVE,
            approvalRequestKind = InboxApprovalRequestKind.COMMAND,
            threadId = "thread-m3b",
            detail = "Run the release verification command.",
            canOperate = true,
            approvalOptions = listOf(InboxApprovalOption("accept", "Allow once"),
                InboxApprovalOption("acceptForSession", "Allow release session"),
                InboxApprovalOption("decline", "Decline"))),
        InboxQueueItem("question", InboxQueueKind.QUESTION, first, office, "Release checks", "Choose release settings",
            environmentId = first,
            requestId = "question",
            responseCapability = InboxResponseCapability.LIVE,
            threadId = "thread-m3b",
            canOperate = true,
            questions = listOf(InboxQuestion("channel", "Which channel?", listOf(InboxQuestionOption("Preview"), InboxQuestionOption("Stable"))),
                InboxQuestion("notes", "Include release notes?", listOf(InboxQuestionOption("Yes"), InboxQuestionOption("No"))))),
        InboxQueueItem("decision", InboxQueueKind.DECISION, second, builder, "Build pipeline", "Choose a build target", environmentId = second, threadId = "thread-pen-relay"),
        InboxQueueItem("handoff", InboxQueueKind.HANDOFF, second, builder, "Build pipeline", "Review the build",
            environmentId = second, threadId = "thread-pen-relay", detail = "Review the build before continuing.", handoffKindLabel = "Handoff", handoffStateLabel = "Pending"),
        InboxQueueItem("secret", InboxQueueKind.SECRET, second, builder, "Deployment", "Sign-in code", environmentId = second, threadId = "thread-pen-relay"),
    ))
}

/** RN packages/goat2-client/src/shared/userInputDraft.ts:79-107,188-207. */
internal fun previewAnswersValid(item: InboxQueueItem, answers: Map<String, InboxQuestionAnswer>): Boolean {
    if (answers.keys.any { key -> item.questions.none { it.id == key } }) return false
    return item.questions.all { question ->
        val offered = question.options.map { it.value ?: it.label.trim() }.toSet()
        when (val answer = answers[question.id]) {
            null -> question.optional
            is InboxQuestionAnswer.Single ->
                question.allowCustomAnswer && (answer.value.isNotBlank() || question.initialAnswer != null) ||
                    !question.multiSelect && answer.value in offered
            is InboxQuestionAnswer.Multiple -> question.multiSelect && answer.values.isNotEmpty() &&
                answer.values.distinct().size == answer.values.size && answer.values.all { it in offered }
        }
    }
}
