package si.goat.mobile.features.bots.work

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotCard
import si.goat.mobile.features.bots.BotPill
import si.goat.mobile.features.bots.BotText
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotApprovalCopy
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.isApprovalLive
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.threads.contextHasAll
import si.goat.mobile.features.threads.detail.CutArgumentsNote
import si.goat.mobile.features.threads.detail.ThreadCodeCellApprovalDetails
import si.goat.mobile.features.threads.mayBeCutSummary
import si.goat.mobile.features.threads.withoutAllowing

/** One open approval of a thread the bot started, directly or through another of its threads. */
internal data class BotChildApproval(val item: InboxQueueItem, val environmentId: String, val threadId: String, val title: String)

/**
 * The open approvals of the bot's delegated threads (MobileBotApprovals.tsx). They come from the inbox the phone already
 * receives. Opening a child thread to read its request would mark the person present there.
 */
internal fun botChildApprovals(
    items: List<InboxQueueItem>,
    threads: List<ThreadSummary>,
    snapshot: GoatBotFullSnapshot,
): List<BotChildApproval> {
    val botEnvironment = snapshot.environmentId ?: return emptyList()
    val raw = LiveGoatBotFullSupport::stripRawThreadId
    val own = (snapshot.chatTabs.map { it.threadId } + listOfNotNull(snapshot.activeThreadId)).mapTo(HashSet()) { botEnvironment to raw(it) }
    if (own.isEmpty()) return emptyList()
    val byKey = threads.associateBy { it.environmentId to raw(it.id) }
    val listed = snapshot.workTasks.flatMap { it.threads }.mapTo(HashSet()) { it.environmentId to raw(it.threadId) }

    fun startedByBot(start: Pair<String, String>): Boolean {
        val seen = HashSet<Pair<String, String>>()
        var key = start
        while (seen.add(key)) {
            if (key in listed) return true
            val thread = byKey[key] ?: return false
            val parent = thread.parentThreadId?.takeIf { it.isNotBlank() } ?: return false
            key = (thread.parentEnvironmentId?.takeIf { it.isNotBlank() } ?: thread.environmentId) to raw(parent)
            if (key in own) return true
        }
        return false
    }

    return items.mapNotNull { item ->
        val environmentId = item.environmentId ?: return@mapNotNull null
        val key = environmentId to raw(item.threadId)
        if (item.kind != InboxQueueKind.APPROVAL || key in own || !startedByBot(key)) return@mapNotNull null
        BotChildApproval(item, environmentId, key.second, byKey[key]?.title?.takeIf { it.isNotBlank() } ?: item.threadTitle.ifBlank { item.title })
    }
}

/** The host cuts a longer request at DECISION_PROMPT_MAX_CHARS characters without saying so (goat2-contracts limits.rs). */
internal fun promptWasCut(detail: String?): Boolean = detail != null && detail.codePointCount(0, detail.length) >= 4_000

/** Anything but a refusal needs the device check, including an answer this version does not know. */
internal fun InboxApprovalOption.approves(): Boolean = decision !in setOf("decline", "cancel")

/** A request that lists no answers may not allow a session grant, so only the two plain answers are offered. One whose text is cut can only be refused. */
private fun InboxQueueItem.offeredOptions(): List<InboxApprovalOption> =
    (approvalOptions ?: listOf(InboxApprovalOption("accept", "Allow once"), InboxApprovalOption("decline", "Decline"))).let { if (isTextCut) it.withoutAllowing() else it }

/** A request without an id here, such as one of a computer this phone cannot reach, is answered in its worker. */
private fun InboxQueueItem.answerable(): Boolean =
    requestRef() != null && canOperate && !paused && !responding && isApprovalLive(grouped = true)

@Stable
private class ChildApprovalAnswers(
    private val inbox: InboxQueueClient,
    private val authorizer: M4CBiometricAuthorizer?,
    private val scope: CoroutineScope,
    private val text: BotText,
) {
    val busy = mutableStateMapOf<String, Boolean>()
    val errors = mutableStateMapOf<String, String>()

    fun answer(approval: BotChildApproval, option: InboxApprovalOption) {
        val shown = approval.item
        if (busy[shown.id] == true) return
        busy[shown.id] = true
        errors.remove(shown.id)
        scope.launch {
            val problem = if (option.approves()) confirm(shown) else null
            val failure = problem ?: dispatch(shown, option)
            if (failure != null) errors[shown.id] = failure
            // After an accepted answer the card stays busy until the inbox drops the item.
            if (failure != null) busy.remove(shown.id)
        }
    }

    /** The bot's own cards ask for the device check before they approve, so these do too. */
    private suspend fun confirm(shown: InboxQueueItem): String? =
        when (val outcome = authorizer?.authorize(GoatBotApprovalCopy.reason(shown.title))) {
            M4CBiometricOutcome.Authorized -> null
            M4CBiometricOutcome.Cancelled -> GoatBotApprovalCopy.BIOMETRIC_CANCELLED
            is M4CBiometricOutcome.Denied -> outcome.detail
            is M4CBiometricOutcome.Unavailable -> outcome.detail
            null -> text.of("Open the worker to approve this request.", "작업 스레드를 열어 이 요청을 승인하세요.")
        }

    private suspend fun dispatch(shown: InboxQueueItem, option: InboxApprovalOption): String? {
        val live = inbox.inboxQueue.value.items.firstOrNull { it.id == shown.id && it.requestRef() == shown.requestRef() }
        val unchanged = live != null && live.answerable() && live.title == shown.title && live.detail == shown.detail &&
            live.approvalReason == shown.approvalReason && live.offeredOptions() == shown.offeredOptions()
        val ref = live?.requestRef()
        if (!unchanged || ref == null) return text.of("This request changed or was already answered.", "이 요청은 바뀌었거나 이미 답했어요.")
        return when (val result = inbox.respondInboxApproval(ref, option.decision)) {
            CoreActionResult.Accepted -> null
            is CoreActionResult.Rejected -> result.message
            is CoreActionResult.Unavailable -> result.reason
            is CoreActionResult.QueuedOffline -> result.message
        }
    }

    fun forgetMissing(open: Set<String>) {
        busy.keys.filterNot(open::contains).forEach(busy::remove)
        errors.keys.filterNot(open::contains).forEach(errors::remove)
    }
}

/** Above the message box: requests the bot's workers wait on, answered here or in the worker's own thread. */
@Composable
internal fun BotChildApprovalsDock(
    snapshot: GoatBotFullSnapshot?,
    authorizer: M4CBiometricAuthorizer?,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    if (snapshot == null || !snapshot.isOnline) return
    val host = LocalRichContentScope.current?.host
    val inbox = host as? InboxQueueClient ?: return
    val client = host as? GoatCoreClient ?: return
    val queue by inbox.inboxQueue.collectAsStateWithLifecycle()
    val workspace by client.workspace.collectAsStateWithLifecycle()
    val approvals = remember(queue.items, workspace.threads, snapshot) { botChildApprovals(queue.items, workspace.threads, snapshot) }
    val text = rememberBotText()
    val scope = rememberCoroutineScope()
    val answers = remember(inbox, authorizer, scope, text) { ChildApprovalAnswers(inbox, authorizer, scope, text) }
    val open = remember(approvals) { approvals.mapTo(HashSet()) { it.item.id } }
    LaunchedEffect(open, answers) { answers.forgetMissing(open) }
    if (approvals.isEmpty()) return
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.35f).dp
    Column(
        Modifier.heightIn(max = maxHeight).verticalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        approvals.forEach { approval ->
            ChildApprovalCard(
                approval = approval,
                answers = answers,
                text = text,
                onOpen = onOpenThread?.takeIf { canOpenThread(approval.environmentId, approval.threadId) }
                    ?.let { go -> { go(approval.environmentId, approval.threadId) } },
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChildApprovalCard(approval: BotChildApproval, answers: ChildApprovalAnswers, text: BotText, onOpen: (() -> Unit)?) {
    val colors = GoatTheme.colors
    val item = approval.item
    val busy = answers.busy[item.id] == true || item.responding
    BotCard {
        Text(
            text.of("Approval from ${approval.title}", "${approval.title}의 승인 요청"),
            style = MaterialTheme.typography.titleSmall,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.semantics { heading() },
        )
        // The start of a text that stands below as a whole would only say it twice.
        val name = item.approvalAppName ?: item.title.takeUnless { mayBeCutSummary(it) && contextHasAll(it, item.detail.orEmpty()) }
        name?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foreground) }
        listOfNotNull(item.detail, item.approvalReason).map { it.trim() }.filter { it.isNotEmpty() && it != item.title }.distinct().forEach {
            Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        item.codeCell?.let { ThreadCodeCellApprovalDetails(it) }
        if (item.codeCell?.isArgumentsCut == true) CutArgumentsNote()
        if (item.isTextCut) {
            Text(stringResource(if (promptWasCut(item.detail)) R.string.b22_bot_prompt_cut else R.string.b34_approval_cut), style = MaterialTheme.typography.bodySmall, color = colors.warning)
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (item.answerable()) {
                item.offeredOptions().forEach { option ->
                    BotPill(
                        label = option.localizedLabel(text),
                        onClick = { answers.answer(approval, option) },
                        about = approval.title,
                        primary = option.decision == "accept",
                        enabled = !busy,
                    )
                }
            }
            if (onOpen != null) BotPill(text.of("Open worker", "작업 스레드 열기"), onOpen, about = approval.title)
        }
        answers.errors[item.id]?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = colors.danger, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive })
        }
    }
}

/** The host's own label unless it is one of the standard answers. */
private fun InboxApprovalOption.localizedLabel(text: BotText): String = when (label) {
    "Allow once" -> text.of(label, "한 번 허용")
    "Allow session" -> text.of(label, "세션 동안 허용")
    "Decline" -> text.of(label, "거절")
    else -> label
}
