package si.goat.mobile.features.threads.composer

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.PlaylistAdd
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.MoveToInbox
import androidx.compose.material.icons.rounded.SubdirectoryArrowLeft
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.vector.ImageVector
import si.goat.mobile.designsystem.components.GoatComposerSendChoice
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.features.threads.detail.ComposerCopy
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.detail.ComposerSendPresentation

/** Resolves send button icon + TalkBack label for active-run Steer vs Queue parity with iOS `ComposerSendPresentation`. */
internal fun resolveComposerSendVisual(
    presentation: ComposerSendPresentation?,
    isOffline: Boolean,
    sendBlockedReason: String?,
    isKorean: Boolean = ComposerCopy.isKorean(),
): Pair<ImageVector, String> {
    if (isOffline) {
        return Icons.Rounded.MoveToInbox to (sendBlockedReason ?: ComposerCopy.queueMessageA11y(isKorean))
    }
    return when (presentation?.action) {
        ComposerDispatchMode.STEER ->
            Icons.Rounded.SubdirectoryArrowLeft to (sendBlockedReason ?: ComposerCopy.steerNowA11y(isKorean))
        ComposerDispatchMode.QUEUE, ComposerDispatchMode.COLLECT ->
            Icons.AutoMirrored.Rounded.PlaylistAdd to (sendBlockedReason ?: ComposerCopy.queueMessageA11y(isKorean))
        else ->
            Icons.Rounded.ArrowUpward to (sendBlockedReason ?: ComposerCopy.sendMessageA11y(isKorean))
    }
}

private object ComposerSendChoiceCopy {
    fun menu(ko: Boolean) = if (ko) "이 메시지를 보낼 방법 선택" else "Choose how to send this message"

    fun title(mode: ComposerDispatchMode, ko: Boolean) = when (mode) {
        ComposerDispatchMode.STEER -> ComposerCopy.steerNowA11y(ko)
        ComposerDispatchMode.QUEUE -> if (ko) "대기열에 추가" else "Queue"
        ComposerDispatchMode.COLLECT -> if (ko) "모아서 보내기" else "Collect"
        ComposerDispatchMode.INTERRUPT -> if (ko) "턴 다시 시작" else "Restart turn"
    }

    fun subtitle(mode: ComposerDispatchMode, ko: Boolean) = when (mode) {
        ComposerDispatchMode.STEER -> if (ko) "에이전트가 하는 일에 끼어듭니다" else "Interrupt what the agent is doing"
        ComposerDispatchMode.QUEUE -> if (ko) "현재 턴이 끝난 뒤 실행합니다" else "Run after the current turn"
        ComposerDispatchMode.COLLECT -> null
        ComposerDispatchMode.INTERRUPT -> if (ko) "이 메시지로 턴을 처음부터 시작합니다" else "Start the turn over with this message"
    }
}

/** Both follow-up modes for the send button's long press, the default one checked. Null when there is no choice. */
@Composable
internal fun rememberComposerSendChoice(
    presentation: ComposerSendPresentation,
    onSend: () -> Unit,
    onAlternateSend: () -> Unit,
): GoatComposerSendChoice? {
    val ko = ComposerCopy.isKorean()
    return remember(presentation, onSend, onAlternateSend, ko) {
        val action = presentation.action
        val alternate = presentation.alternate
        if (!presentation.offersFollowUpChoice || action == null || alternate == null) return@remember null
        fun item(mode: ComposerDispatchMode, selected: Boolean, onClick: () -> Unit) = GoatMenuAction(
            id = mode.name,
            title = ComposerSendChoiceCopy.title(mode, ko),
            subtitle = ComposerSendChoiceCopy.subtitle(mode, ko),
            selected = selected,
            onClick = onClick,
        )
        GoatComposerSendChoice(
            label = ComposerSendChoiceCopy.menu(ko),
            items = listOf(item(action, selected = true, onSend), item(alternate, selected = false, onAlternateSend)),
        )
    }
}
