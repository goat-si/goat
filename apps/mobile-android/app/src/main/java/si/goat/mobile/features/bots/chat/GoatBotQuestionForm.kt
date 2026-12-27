package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.detail.ThreadPendingQuestionCard
import si.goat.mobile.features.threads.detail.ThreadPendingRequestsState
import si.goat.mobile.features.threads.detail.ThreadQuestionDraftView

private val DraftSaver = Saver<ThreadPendingRequestsState, String>(save = { it.saved() }, restore = ThreadPendingRequestsState::restored)

/** The card is as high as its questions. The chat around it scrolls. */
private val AnyHeight = 10_000.dp

/** A request of the bot with several questions, on the card of a thread. They are answered together, so none goes missing. */
@Composable
internal fun GoatBotQuestionForm(
    entryId: String,
    form: PendingUserInput,
    canAnswer: Boolean,
    isSending: Boolean,
    onAnswer: (Map<String, List<String>>) -> Unit,
) {
    val drafts = rememberSaveable(entryId, saver = DraftSaver) { ThreadPendingRequestsState() }
    var collapsed by rememberSaveable(entryId) { mutableStateOf(false) }
    var edits by remember { mutableIntStateOf(0) }
    val answers = remember(edits, drafts, form) {
        drafts.adopt(form)
        if (form.isItemOnly) null else drafts.answersOrNull(form)
    }
    ThreadPendingQuestionCard(
        // Dismissing is for the thread and the Inbox, as on the card of a single question.
        request = form.copy(dismissible = false),
        drafts = ThreadQuestionDraftView(
            selectedValues = { drafts.selectedValues(form.requestId, it) },
            customAnswer = { id -> drafts.customAnswer(form.requestId, id, form.questions.firstOrNull { it.id == id }?.initialAnswer) },
        ),
        canSubmit = answers != null,
        canOperateThread = canAnswer || isSending,
        responding = isSending,
        collapsed = collapsed,
        maxHeight = AnyHeight,
        onToggleCollapsed = { collapsed = !collapsed },
        onSelectOption = { question, value -> drafts.selectUserInputOption(form.requestId, question, value); edits++ },
        onChangeCustomAnswer = { id, text -> drafts.changeUserInputCustomAnswer(form.requestId, id, text); edits++ },
        onSubmit = { answers?.let(onAnswer) },
        onDismiss = {},
        onStop = null,
    )
}
