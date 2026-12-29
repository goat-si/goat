package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import si.goat.mobile.features.bots.face.BotFaceCues
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.face.BotFaceMove
import si.goat.mobile.features.bots.face.BotFaceShell
import si.goat.mobile.features.bots.face.ThreadFaceFacts

/** What the bot's face says in its open chat: the chat's own requests and live turn, over what the cards say. */
internal fun GoatBotFullUiState.faceInput(): BotFaceInput {
    val chat = snapshot ?: return BotFaceInput(away = true)
    val cards = chat.face ?: BotFaceInput()
    if (chat.refusedBy != null) return BotFaceInput(away = true)
    if (chat.availability == GoatBotAvailability.CONNECTING) return BotFaceInput(connecting = true)
    if (!chat.isReachable) return BotFaceInput(away = true)
    if (GoatBotLiveStatusResolver.waitsOnPerson(chat, closedApprovalIds)) {
        return cards.copy(waitingCount = cards.waitingCount.coerceAtLeast(1))
    }
    val turn = GoatBotLiveStatusResolver.deriveStatus(this) as? GoatBotLiveStatus.Phase ?: return cards
    // Until the first step of the answer, the bot reads what the person wrote.
    val question = chat.entries.lastOrNull { it is GoatBotEntry.User }
    val isReading = turn.phase == GoatBotLivePhase.THINKING && !hasStreamingTail && question != null && question === chat.entries.last()
    return cards.copy(
        unansweredSinceMs = if (isReading) question?.createdAtMillis else null,
        shell = (cards.shell ?: BotFaceShell(ThreadFaceFacts.RUNNING)).copy(
            status = ThreadFaceFacts.RUNNING, runStatus = ThreadFaceFacts.RUNNING, runCompletedAtMs = null,
        ),
    )
}

@Composable
internal fun rememberFaceInput(state: GoatBotFullUiState): BotFaceInput =
    remember(state.snapshot, state.closedApprovalIds, state.rows, state.hasStreamingTail) { state.faceInput() }

/** The face over an empty chat looks down at what the person types and nods when it is sent. */
@Composable
internal fun FaceFollowsComposer(state: GoatBotFullUiState, cues: BotFaceCues) {
    var isFirst by remember { mutableStateOf(true) }
    LaunchedEffect(state.composerText) {
        if (!isFirst && state.composerText.isNotEmpty()) cues.lookAt(0f, -1f, LOOK_MS)
        isFirst = false
    }
    LaunchedEffect(state.isSending) { if (state.isSending) cues.play(BotFaceMove.NOD) }
}

private const val LOOK_MS = 1_400L
