package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.LocalOverscrollConfiguration
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.features.bots.work.BotChatApprovalCodec
import si.goat.mobile.features.bots.work.ChatApprovalWord
import si.goat.mobile.features.richcontent.selection.MessageSelectionFocus
import si.goat.mobile.features.richcontent.selection.keepWordsUnderFinger

private val BottomPullDistance = 72.dp

/**
 * Drops the keyboard on a tap or a drag over the messages. It watches the finger before the rows do and takes nothing, so
 * links, buttons and long presses work as before. Leaving the field commits a Hangul syllable that is still open.
 *
 * Selected words have the focus themselves and end when they lose it. So a finger that goes on after a long press, which selects more
 * words, and a scroll with words selected leave the focus alone. A tap ends the selection. See also [keepWordsUnderFinger].
 */
internal fun Modifier.dismissKeyboardOnTouch(): Modifier = composed {
    val focusManager by rememberUpdatedState(LocalFocusManager.current)
    pointerInput(Unit) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            while (true) {
                val change = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id } ?: break
                val moved = (change.position - down.position).getDistance() > viewConfiguration.touchSlop
                val tapped = !change.pressed && change.uptimeMillis - down.uptimeMillis < viewConfiguration.longPressTimeoutMillis
                if (tapped || moved && !MessageSelectionFocus.isHeld) focusManager.clearFocus()
                if (moved || !change.pressed) break
            }
        }
    }.keepWordsUnderFinger()
}

/** Counts how far a finger pulls past the newest message; the list itself cannot scroll there. */
internal class BottomPullConnection(private val thresholdPx: Float, private val onPulled: () -> Unit) : NestedScrollConnection {
    private var pulled = 0f

    override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
        if (source == NestedScrollSource.UserInput) {
            pulled = if (available.y < 0f) pulled - available.y else if (consumed.y != 0f) 0f else pulled
        }
        return Offset.Zero
    }

    override suspend fun onPreFling(available: Velocity): Velocity {
        val reached = pulled >= thresholdPx
        pulled = 0f
        if (reached) onPulled()
        return Velocity.Zero
    }
}

/** Refresh by pulling down at the oldest message, or by pulling up past the newest one, where a thread usually rests. */
@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadFeedRefreshBox(
    isRefreshing: Boolean,
    onRefresh: (() -> Unit)?,
    modifier: Modifier = Modifier,
    content: @Composable BoxScope.() -> Unit,
) {
    // The end of the feed is flush: it does not stretch and spring back under a fast scroll.
    val flush: @Composable BoxScope.() -> Unit = { CompositionLocalProvider(LocalOverscrollConfiguration provides null) { content() } }
    if (onRefresh == null) {
        Box(modifier, content = flush)
        return
    }
    val latest = rememberUpdatedState(onRefresh)
    val threshold = with(LocalDensity.current) { BottomPullDistance.toPx() }
    val bottomPull = remember(threshold) { BottomPullConnection(threshold) { latest.value() } }
    PullToRefreshBox(
        isRefreshing = isRefreshing,
        onRefresh = onRefresh,
        modifier = modifier.nestedScroll(bottomPull),
        content = flush,
    )
}

/** A running or finished refresh of the thread. */
internal data class ThreadFeedRefresh(val isRefreshing: Boolean, val onRefresh: () -> Unit)

/** One refresh at a time; a problem is told in the composer's notice line. */
@Composable
internal fun rememberThreadRefresh(coreClient: GoatCoreClient, threadKey: String, onProblem: (String) -> Unit): ThreadFeedRefresh {
    val scope = rememberCoroutineScope()
    var refreshing by remember(coreClient, threadKey) { mutableStateOf(false) }
    val context by rememberUpdatedState(LocalContext.current)
    val refresher = remember(coreClient, threadKey) {
        ThreadRefresher(coreClient, threadKey, stillTrying = { context.getString(R.string.b22t_still_reaching, it) })
    }
    val report by rememberUpdatedState(onProblem)
    return ThreadFeedRefresh(refreshing) {
        if (!refreshing) {
            refreshing = true
            scope.launch {
                try {
                    ComposerCopy.formatActionError(refresher.refresh())?.let(report)
                } finally {
                    refreshing = false
                }
            }
        }
    }
}

/**
 * With an approval open the composer reads "Decline with feedback": sending answers the approval with the typed reason, or
 * with the word itself when that is a plain "yes" or "no", as on Web. Commands and an empty draft go the usual way.
 */
internal fun declineApprovalWithDraft(viewModel: ThreadViewModel, controller: ThreadFeedController, filesNotice: String): Boolean {
    val draft = viewModel.uiState.value
    val feedback = draft.draftText.trim()
    if (!draft.hasSnapshot || feedback.isEmpty() || feedback.startsWith("/")) return false
    val approval = controller.uiState.value
    if (approval.approval == null || approval.approvalClosed) return false
    if (approval.approval.isTextCut && BotChatApprovalCodec.classify(feedback) == ChatApprovalWord.ACCEPT) {
        // Nobody can approve what is not on screen, and a "yes" is no reason to decline.
        viewModel.showApprovalIncomplete()
        return true
    }
    if (draft.attachments.isNotEmpty()) {
        viewModel.showFeedback(filesNotice)
        return true
    }
    val quote = draft.quote
    // Feedback has no field for a quote.
    val decline = { controller.declineWithFeedback(QuotedReplies.written(quote, feedback)) {
        if (viewModel.uiState.value.draftText.trim() == feedback) viewModel.updateDraftText("")
        if (quote != null && viewModel.uiState.value.quote == quote) viewModel.setQuote(null)
    } }
    val typed = BotChatApprovalCodec.classify(feedback)?.takeIf { approval.canOperateThread && approval.presentation.confirmsRequests }
    if (quote != null && typed == ChatApprovalWord.ACCEPT) {
        // The "yes" answers the quoted words, which need not be about this request.
        viewModel.showApprovalNeedsTap()
        return true
    }
    val word = typed?.takeIf { quote == null } ?: return decline()
    if (approval.respondingRequestId != null) return true
    val requestId = approval.approval.requestId
    val isStillOpen = { controller.uiState.value.let { it.approval?.requestId == requestId && !it.approvalClosed && it.respondingRequestId == null } }
    viewModel.answerApproval(
        shown = approval.approval,
        isStillOpen = isStillOpen,
        // A "no" that chat cannot deliver is still a reason to decline the same card. A "yes" never is.
        otherwise = { word == ChatApprovalWord.DECLINE && isStillOpen() && decline() },
    )
    return true
}
