package si.goat.mobile.features.threads.detail

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior
import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import java.util.Locale

/** What the empty composer field says. The field looks up the text, so the state behind it needs no Android context. */
internal enum class ComposerPlaceholder(@StringRes val text: Int) {
    CONNECT_HOST(R.string.b29_composer_connect_host),
    DECLINE_WITH_FEEDBACK(R.string.b29_composer_decline_with_feedback),
    ASK_ANYTHING(R.string.b29_composer_ask_anything),
}

/**
 * EN/KO localized copy for Thread Composer, Queue Strip, Model Picker runtime modes, and
 * `reset_preflight_blocker` / `switch_blocker` error UX (`S2-P1-14`, `S1-P0-7`, `S1-P0-10`).
 */
internal object ComposerCopy {
    fun isKorean(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.equals("ko", ignoreCase = true)

    fun sendMessageA11y(ko: Boolean = isKorean()): String =
        if (ko) "메시지 보내기" else "Send message"

    fun queueMessageA11y(ko: Boolean = isKorean()): String =
        if (ko) "메시지 대기열에 추가" else "Queue message"

    fun stopRunA11y(ko: Boolean = isKorean()): String =
        if (ko) "실행 중지" else "Stop run"

    fun chipAccessibilityLabel(
        selection: ComposerSelection,
        indicators: ComposerChipIndicators,
        ko: Boolean = isKorean(),
        accountName: String? = null,
    ): String {
        val parts = buildList {
            add((if (ko) "모델 " else "Model ") + selection.modelLabel)
            accountName?.let(::add)
            when (indicators.speedBolts) {
                1 -> add(if (ko) "빠름" else "Fast")
                2 -> add(if (ko) "초고속" else "Ultrafast")
            }
            if (indicators.persistent) add(if (ko) "지속 모드" else "Persistent")
            indicators.effortLabel?.let { add((if (ko) "추론 " else "Effort ") + it) }
            indicators.modeLabel?.let { add((if (ko) "모드 " else "Mode ") + it) }
        }
        val suffix = if (ko) ". 모델 및 추론 강도 변경" else ". Change model and effort"
        return parts.joinToString(", ") + suffix
    }

    fun queueCountSummary(count: Int, ko: Boolean = isKorean()): String =
        if (ko) "대기열 ${count}개" else "$count queued"

    fun heldTurnSummary(reason: String?, ko: Boolean = isKorean()): String = when {
        reason == "restart_survivor" && ko -> "재시작 후 보류된 턴 활성"
        reason == "restart_survivor" -> "Held turn active after restart"
        ko -> "보류된 턴 활성"
        else -> "Held turn active"
    }

    fun resumeLabel(ko: Boolean = isKorean()): String = if (ko) "재개" else "Resume"
    fun stopHeldTurnLabel(ko: Boolean = isKorean()): String = if (ko) "보류된 턴 중지" else "Stop held turn"
    fun editQueuedPlaceholder(ko: Boolean = isKorean()): String = if (ko) "대기 중인 메시지 수정" else "Edit queued message"
    fun saveLabel(ko: Boolean = isKorean()): String = if (ko) "저장" else "Save"
    fun cancelLabel(ko: Boolean = isKorean()): String = if (ko) "취소" else "Cancel"
    fun steerNowA11y(ko: Boolean = isKorean()): String = if (ko) "지금 방향 전환" else "Steer now"
    fun moveUpA11y(ko: Boolean = isKorean()): String = if (ko) "위로 이동" else "Move up"
    fun moveDownA11y(ko: Boolean = isKorean()): String = if (ko) "아래로 이동" else "Move down"
    fun removeQueuedA11y(ko: Boolean = isKorean()): String = if (ko) "대기 메시지 삭제" else "Remove queued message"
    fun runtimeSectionHeader(ko: Boolean = isKorean()): String = if (ko) "실행 권한" else "Runtime"
    fun runtimeA11y(rawMode: String, ko: Boolean = isKorean()): String =
        (if (ko) "실행 권한, " else "Runtime, ") + ComposerRuntimeMode.displayLabel(rawMode, ko)

    /**
     * Formats host refusal / `reset_preflight_blocker` / `switch_blocker` / `queue_revision_mismatch`
     * messages with clean EN/KO blocker copy without hiding the underlying refusal reason.
     */
    fun formatBlockerError(
        message: String,
        reason: String? = null,
        ko: Boolean = isKorean(),
    ): String {
        val cleanMsg = message.trim()
        val lowerMsg = cleanMsg.lowercase(Locale.US)
        val lowerReason = reason?.trim()?.lowercase(Locale.US).orEmpty()
        if (!ko) {
            return cleanMsg.ifEmpty {
                when (lowerReason) {
                    "queue_revision_mismatch" -> "Queue changed on the host; refresh and try again."
                    "thread_running" -> "This thread is busy right now; try again once it settles."
                    "invalid_request" -> "Resolve the pending blocker before retrying."
                    else -> "Action could not be completed."
                }
            }
        }
        return when {
            lowerMsg.contains("being forked") ->
                "스레드를 분기하는 중입니다. 분기가 완료된 후 다시 시도해 주세요."
            lowerMsg.contains("unconfirmed message") || lowerMsg.contains("resend or drop") ->
                "확인되지 않은 메시지를 다시 보내거나 삭제한 후 계속해 주세요."
            lowerMsg.contains("steer is currently in flight") ->
                "방향 전환 요청을 처리하는 중입니다. 완료된 후 다시 시도해 주세요."
            lowerMsg.contains("answer the open request") ->
                "열려 있는 요청에 먼저 응답한 후 공급자를 변경해 주세요."
            lowerMsg.contains("thread is running") || lowerReason == "thread_running" ->
                "스레드가 실행 중입니다. 완료된 후 다시 시도해 주세요."
            lowerReason == "queue_revision_mismatch" || lowerMsg.contains("queue revision") || lowerMsg.contains("queue changed") ->
                "호스트의 대기열이 변경되었습니다. 새로고침 후 다시 시도해 주세요."
            cleanMsg.isNotEmpty() -> cleanMsg
            else -> "요청을 완료할 수 없습니다."
        }
    }

    fun formatActionError(result: CoreActionResult, ko: Boolean = isKorean()): String? = when (result) {
        CoreActionResult.Accepted -> null
        is CoreActionResult.QueuedOffline -> result.message
        is CoreActionResult.Unavailable -> result.reason
        is CoreActionResult.Rejected -> formatBlockerError(result.message, result.reason, ko)
    }
}

/**
 * 48dp jump-to-bottom threshold mirroring iOS `ThreadFeedScrollView.swift:624-628` (`distanceFromBottom <= 48`).
 * For Compose `LazyColumn(reverseLayout = true)`, index 0 is the bottom of the feed.
 */
internal object ThreadFeedEndFollow {
    val DEFAULT_THRESHOLD_DP: Dp = 48.dp

    fun shouldShowJumpToBottom(
        firstVisibleItemIndex: Int,
        firstVisibleItemScrollOffsetPx: Int,
        thresholdPx: Int,
    ): Boolean {
        if (firstVisibleItemIndex > 0) return true
        return firstVisibleItemScrollOffsetPx > thresholdPx.coerceAtLeast(0)
    }

    fun shouldShowJumpToBottom(listState: LazyListState, thresholdPx: Int): Boolean {
        if (!listState.canScrollBackward) return false
        // The newest row can be a small one. While it is laid out, its place says how far the end is.
        listState.layoutInfo.visibleItemsInfo.firstOrNull { it.index == 0 }?.let { newest -> return -newest.offset > thresholdPx }
        return shouldShowJumpToBottom(
            firstVisibleItemIndex = listState.firstVisibleItemIndex,
            firstVisibleItemScrollOffsetPx = listState.firstVisibleItemScrollOffset,
            thresholdPx = thresholdPx,
        )
    }
}

/** Connection phase for [ComposerConnectionNotice], mirroring iOS `ComposerConnectionNotice.swift`. */
enum class ComposerConnectionPhase {
    CONNECTED,
    CONNECTING,
    RECONNECTING,
    OFFLINE,
    REFUSED,
}

fun CoreConnectionState.toComposerConnectionPhase(isSnapshotOffline: Boolean): ComposerConnectionPhase = when (this) {
    is CoreConnectionState.Connected -> if (isSnapshotOffline) ComposerConnectionPhase.OFFLINE else ComposerConnectionPhase.CONNECTED
    is CoreConnectionState.Connecting -> ComposerConnectionPhase.CONNECTING
    is CoreConnectionState.Reconnecting -> ComposerConnectionPhase.RECONNECTING
    is CoreConnectionState.AuthExpired -> ComposerConnectionPhase.REFUSED
    is CoreConnectionState.Error,
    is CoreConnectionState.Unbound,
    CoreConnectionState.Disconnected,
    -> ComposerConnectionPhase.OFFLINE
}

/**
 * Quiet offline/reconnecting notice above the composer capsule (iOS `ComposerConnectionNotice.swift:5-95`,
 * RN `ComposerConnectionNotice.tsx:46-72`).
 */
data class ComposerConnectionNotice(
    val title: String,
    val detail: String,
    val showsSpinner: Boolean,
    val isOffline: Boolean,
) {
    val rowText: String get() = "$title · $detail"
    val accessibilityLabel: String get() = "$title. $detail"

    companion object {
        const val RECONNECT_GRACE_MS: Long = 5_000L

        fun resolve(
            phase: ComposerConnectionPhase,
            machineLabel: String?,
            snapshotCapturedAtMs: Long?,
            nowMs: Long,
            liveReconnectStartedAtMs: Long? = null,
            isKorean: Boolean = ComposerCopy.isKorean(),
        ): ComposerConnectionNotice? {
            if (phase == ComposerConnectionPhase.CONNECTED || phase == ComposerConnectionPhase.REFUSED) return null
            val capturedAt = snapshotCapturedAtMs ?: return null
            val isReconnecting = phase == ComposerConnectionPhase.CONNECTING || phase == ComposerConnectionPhase.RECONNECTING
            if (isReconnecting && liveReconnectStartedAtMs != null && (nowMs - liveReconnectStartedAtMs) < RECONNECT_GRACE_MS) {
                return null
            }
            val machine = machineLabel?.trim()?.takeIf { it.isNotEmpty() }
                ?: if (isKorean) "이 컴퓨터" else "This machine"
            val title = when {
                isReconnecting && isKorean -> "${machine}에 다시 연결 중…"
                isReconnecting -> "Reconnecting to $machine…"
                isKorean -> "$machine 오프라인"
                else -> "$machine is offline"
            }
            val age = ageText(capturedAt, nowMs, isKorean)
            val detail = if (isKorean) "${age} 마지막 상태 표시 중" else "Showing $age"
            return ComposerConnectionNotice(
                title = title,
                detail = detail,
                showsSpinner = isReconnecting,
                isOffline = !isReconnecting,
            )
        }

        fun liveReconnectStart(
            previous: ComposerConnectionPhase?,
            next: ComposerConnectionPhase,
            previousStartMs: Long?,
            nowMs: Long,
        ): Long? {
            val reconnecting = next == ComposerConnectionPhase.CONNECTING || next == ComposerConnectionPhase.RECONNECTING
            if (!reconnecting) return null
            if (previous == ComposerConnectionPhase.CONNECTED) return nowMs
            return if (previous == ComposerConnectionPhase.CONNECTING || previous == ComposerConnectionPhase.RECONNECTING) {
                previousStartMs
            } else {
                null
            }
        }

        internal fun ageText(capturedAtMs: Long, nowMs: Long, isKorean: Boolean = ComposerCopy.isKorean()): String {
            val minutes = ((nowMs - capturedAtMs).coerceAtLeast(0L) / 60_000L).toInt()
            return when {
                minutes < 1 -> if (isKorean) "방금 전" else "last state just now"
                minutes < 60 -> if (isKorean) "${minutes}분 전" else "last state $minutes min ago"
                minutes < 48 * 60 -> {
                    val hours = minutes / 60
                    if (isKorean) "${hours}시간 전" else "last state $hours h ago"
                }
                else -> {
                    val days = minutes / (60 * 24)
                    if (isKorean) "${days}일 전" else "last state $days d ago"
                }
            }
        }
    }
}

@Composable
internal fun ComposerConnectionNoticeRow(
    phase: ComposerConnectionPhase,
    machineLabel: String?,
    snapshotCapturedAtMs: Long?,
    liveReconnectStartedAtMs: Long?,
    modifier: Modifier = Modifier,
) {
    // An open thread knows more: what is saved, how long the load takes, and how to try again.
    LocalThreadOpenNotice.current?.let {
        ThreadOpenNoticeRow(it, modifier)
        return
    }
    if (phase == ComposerConnectionPhase.CONNECTED || phase == ComposerConnectionPhase.REFUSED || snapshotCapturedAtMs == null) {
        return
    }
    var nowMs by remember(phase, snapshotCapturedAtMs, liveReconnectStartedAtMs) {
        mutableLongStateOf(System.currentTimeMillis())
    }
    val inGrace = (phase == ComposerConnectionPhase.CONNECTING || phase == ComposerConnectionPhase.RECONNECTING) &&
        liveReconnectStartedAtMs != null &&
        (nowMs - liveReconnectStartedAtMs) < ComposerConnectionNotice.RECONNECT_GRACE_MS
    LaunchedEffect(phase, snapshotCapturedAtMs, liveReconnectStartedAtMs, inGrace) {
        while (true) {
            delay(if (inGrace) 1_000L else 60_000L)
            nowMs = System.currentTimeMillis()
        }
    }
    val notice = ComposerConnectionNotice.resolve(
        phase = phase,
        machineLabel = machineLabel,
        snapshotCapturedAtMs = snapshotCapturedAtMs,
        nowMs = nowMs,
        liveReconnectStartedAtMs = liveReconnectStartedAtMs,
    ) ?: return
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 6.dp, vertical = 4.dp)
            .semantics(mergeDescendants = true) { contentDescription = notice.accessibilityLabel },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (notice.showsSpinner) {
            CircularProgressIndicator(
                modifier = Modifier.size(12.dp),
                strokeWidth = 1.5.dp,
                color = colors.foregroundMuted,
            )
        } else {
            Icon(
                imageVector = Icons.Rounded.WifiOff,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(12.dp),
            )
        }
        Text(
            text = notice.rowText,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Hardware keyboard Return/Enter behavior matching iOS `ComposerReturnKeyDecision`
 * (`ComposerTextEditor.swift:7-38`) and Settings `SettingsReturnKeyBehavior`.
 */
data class ComposerReturnKeyModifiers(
    val shift: Boolean = false,
    val commandOrCtrl: Boolean = false,
)

sealed interface ComposerReturnKeyDecision {
    data class Send(val alternate: Boolean) : ComposerReturnKeyDecision
    data object Newline : ComposerReturnKeyDecision

    companion object {
        fun decide(
            enterBehavior: SettingsReturnKeyBehavior,
            modifiers: ComposerReturnKeyModifiers,
        ): ComposerReturnKeyDecision = when (enterBehavior) {
            SettingsReturnKeyBehavior.SEND_MESSAGE -> when {
                modifiers.commandOrCtrl -> Send(alternate = true)
                modifiers.shift -> Newline
                else -> Send(alternate = false)
            }
            SettingsReturnKeyBehavior.INSERT_NEW_LINE -> when {
                modifiers.commandOrCtrl -> Send(alternate = modifiers.shift)
                else -> Newline
            }
        }
    }
}

/**
 * Intercepts hardware keyboard Return/Enter keys on the composer text field according to
 * [enterBehavior] (`S2-P1-6`). Soft-keyboard IME events that aren't KeyDown Enter pass through untouched.
 */
internal fun Modifier.composerHardwareEnterKey(
    enterBehavior: SettingsReturnKeyBehavior,
    canSend: Boolean,
    onHardwareSend: (alternate: Boolean) -> Unit,
): Modifier = onPreviewKeyEvent { event ->
    if (event.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
    val isEnter = event.key == Key.Enter || event.key == Key.NumPadEnter
    if (!isEnter) return@onPreviewKeyEvent false
    val decision = ComposerReturnKeyDecision.decide(
        enterBehavior = enterBehavior,
        modifiers = ComposerReturnKeyModifiers(
            shift = event.isShiftPressed,
            commandOrCtrl = event.isCtrlPressed || event.isMetaPressed,
        ),
    )
    when (decision) {
        ComposerReturnKeyDecision.Newline -> false
        is ComposerReturnKeyDecision.Send -> {
            if (canSend) {
                onHardwareSend(decision.alternate)
                true
            } else {
                false
            }
        }
    }
}

/**
 * Shared error-propagation helper for `ThreadSheetDestinations.kt` (`S1-P0-10`) so Fork, Clear
 * session, Model picker, Queue actions, and Stop never silently discard `CoreActionResult` or
 * dismiss the sheet when a host blocker (`reset_preflight_blocker`) rejects the action.
 */
internal object ThreadSheetActionHelper {
    fun evaluateResult(
        result: CoreActionResult,
        ko: Boolean = ComposerCopy.isKorean(),
    ): Pair<Boolean, String?> = when (result) {
        CoreActionResult.Accepted -> true to null
        is CoreActionResult.QueuedOffline -> true to result.message
        is CoreActionResult.Unavailable -> false to result.reason
        is CoreActionResult.Rejected -> false to ComposerCopy.formatBlockerError(result.message, result.reason, ko)
    }

    @Composable
    fun BlockerBanner(
        errorMessage: String?,
        onDismiss: () -> Unit,
    ) {
        val message = errorMessage?.takeIf { it.isNotBlank() } ?: return
        Box(modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
            GoatFeedbackBanner(
                message = message,
                isWarning = true,
                onDismiss = onDismiss,
            )
        }
    }

    /**
     * Retries loading an uncached or errored thread: reconnects its host when offline and re-triggers
     * `observeThread(threadId)` so `read_page` runs immediately once connected (Board seq 920 P0). Over a connection that
     * works only the messages are asked for again. One that stays silent for three seconds is replaced.
     */
    suspend fun retryThreadLoad(
        coreClient: si.goat.mobile.core.models.GoatCoreClient,
        threadId: String,
        hasRetainedSnapshot: Boolean,
    ): String? {
        val envId = si.goat.mobile.core.models.HostScopedThreadId.parse(threadId).environmentId
        val snapBefore = coreClient.observeThread(threadId).value
        val live = resolveLiveThreadRuntime(coreClient)
        val isLive = live != null
        val needsReconnect = (!isLive && coreClient.workspace.value.isOffline) || snapBefore?.isOffline == true
        if (live != null && !needsReconnect) {
            // The app's own client keeps one flow per thread, so looking at it again asks for nothing.
            live.ensureThreadSubscribed(live.resolveScopedThreadId(threadId), loadInitialPage = true)
            // A load that still waits is not asked for twice. Whether its connection works is worth knowing now.
            live.fastRecovery.probeNow(envId)
            return null
        }
        var reconnectOutcome: CoreActionResult? = null
        if (needsReconnect) {
            reconnectOutcome = if (envId.isNotBlank()) {
                coreClient.reconnectNewTaskEnvironment(envId)
            } else {
                coreClient.reconnectActiveHost()
            }
        }
        val refreshOutcome = coreClient.refreshWorkspace()
        val snapAfter = coreClient.observeThread(threadId).value
        if (isLive) return null // The thread itself says how it went, in the person's language.
        if (refreshOutcome == CoreActionResult.Accepted || reconnectOutcome == CoreActionResult.Accepted) {
            return if (snapAfter == null && !hasRetainedSnapshot) "Thread snapshot is unavailable." else null
        }
        return ComposerCopy.formatActionError(reconnectOutcome ?: refreshOutcome)
    }
}
