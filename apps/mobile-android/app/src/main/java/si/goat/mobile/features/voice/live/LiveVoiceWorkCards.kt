package si.goat.mobile.features.voice.live

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.MenuBook
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.AdsClick
import androidx.compose.material.icons.rounded.Build
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Language
import androidx.compose.material.icons.rounded.Power
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatDateFormats
import si.goat.mobile.designsystem.l10n.firstLocale
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** One thing the agent did or asks about during a call, aligned with RN `LiveActivityRow.tsx`. */
data class LiveVoiceWorkCard(
    val work: LiveV2WorkNotice,
    val firstSeq: Long,
    /** What the person answered, before the host reports the outcome. */
    val decision: Boolean? = null,
) {
    val needsApproval: Boolean
        get() = work.state == LiveV2WorkState.NEEDS_CONFIRMATION && decision == null

    val isOpenRequest: Boolean
        get() = needsApproval || work.state == LiveV2WorkState.NEEDS_INPUT

    val isRunning: Boolean
        get() = work.state == LiveV2WorkState.RUNNING

    /** The host asks for an answer "in the thread" without a link when that is the call's own thread. */
    val threadToOpen: String?
        get() = work.threadId ?: work.targetRef.takeIf { work.state == LiveV2WorkState.NEEDS_INPUT }?.let(::liveVoiceThreadId)

    val canDecline: Boolean
        get() = needsApproval && work.requestId != null

    /** Approving needs the exact payload on screen. Without it the person can only decline here. */
    val canApprove: Boolean
        get() = canDecline && work.canApprove && !work.summary.isNullOrBlank()
}

/**
 * Work items of one call. Revisions only move forward and an answered request never opens again,
 * also when a resync snapshot still carries it. Callers hold the session lock.
 */
internal class LiveVoiceWorkCardReducer {
    private val byJob = linkedMapOf<String, LiveVoiceWorkCard>()
    private val revisions = linkedMapOf<String, Long>()
    private val decided = linkedMapOf<String, Boolean>()

    val cards: List<LiveVoiceWorkCard>
        get() = byJob.values.toList()

    fun apply(work: LiveV2WorkNotice, seq: Long): Boolean {
        if (work.revision <= (revisions[work.jobId] ?: -1L)) return false
        revisions[work.jobId] = work.revision
        trim(revisions)
        val existing = byJob[work.jobId]
        // The host is still preparing it: there is nothing to show until it asks or runs.
        if (existing == null && work.state == LiveV2WorkState.PROPOSED) return false
        byJob[work.jobId] = LiveVoiceWorkCard(work, existing?.firstSeq ?: seq, work.requestId?.let(decided::get))
        trim(byJob)
        return true
    }

    /** A snapshot lists every job the host still knows, so it replaces the cards. */
    fun restore(jobs: List<LiveV2WorkNotice>, throughSeq: Long) {
        val seqs = byJob.mapValues { it.value.firstSeq }
        byJob.clear()
        revisions.clear()
        jobs.forEach { apply(it, seqs[it.jobId] ?: throughSeq) }
    }

    fun decide(requestId: String, approve: Boolean): Boolean {
        val card = byJob.values.firstOrNull { it.work.requestId == requestId } ?: return false
        if (if (approve) !card.canApprove else !card.canDecline) return false
        decided[requestId] = approve
        byJob[card.work.jobId] = card.copy(decision = approve)
        return true
    }

    /** The answer was never sent, so the question is open again. */
    fun reopen(requestId: String): Boolean {
        if (decided.remove(requestId) == null) return false
        val card = byJob.values.firstOrNull { it.work.requestId == requestId } ?: return false
        byJob[card.work.jobId] = card.copy(decision = null)
        return true
    }

    /** Drops questions nobody can answer any more and returns the request ids left unanswered. */
    fun endSession(): List<String> {
        val open = byJob.values.filter { it.canDecline }.mapNotNull { it.work.requestId }
        byJob.values.removeAll { it.isOpenRequest || it.isRunning || it.work.state == LiveV2WorkState.NEEDS_CONFIRMATION }
        revisions.clear()
        decided.clear()
        return open
    }

    fun clear() {
        byJob.clear()
        revisions.clear()
        decided.clear()
    }

    private fun trim(map: MutableMap<String, *>) {
        while (map.size > MAX_WORK_CARDS) map.remove(map.keys.first())
    }

    private companion object {
        const val MAX_WORK_CARDS = 100
    }
}

/** EN/KO copy of the live call surfaces. Korean follows RN `translations/ko.json`. */
class LiveVoiceStrings private constructor(private val ko: Boolean) {
    private fun t(en: String, korean: String): String = if (ko) korean else en

    val title get() = t("Live Voice", "음성 대화")
    val ownKey get() = t("BYOK ready", "내 키 사용")
    val hostDefault get() = t("Host default", "호스트 기본값")
    val you get() = t("You", "나")
    val interrupted get() = t("Interrupted", "중단됨")
    val live get() = t("Live", "실시간")
    val mute get() = t("Mute", "음소거")
    val unmute get() = t("Unmute", "음소거 해제")
    val interrupt get() = t("Interrupt", "말 멈추기")
    val end get() = t("End", "종료")
    val endCall get() = t("End call", "통화 종료")
    val start get() = t("Start", "시작")
    val retry get() = t("Retry", "다시 시도")
    val open get() = t("Open live voice", "음성 대화 열기")
    val close get() = t("Close live voice", "음성 대화 닫기")
    val minimize get() = t("Minimize call", "통화 화면 접기")
    val micMuted get() = t("Microphone muted", "마이크 꺼짐")
    val speakReplies get() = t("Speak replies", "답변 읽어 주기 켜기")
    val silenceReplies get() = t("Silence replies", "답변 읽어 주기 끄기")
    val repliesOff get() = t("Replies silenced", "답변 음성 꺼짐")
    val jumpToLatest get() = t("Jump to latest", "최근 대화로")
    val negotiating get() = t("Negotiating audio stream", "음성을 연결하는 중")
    val restoring get() = t("Restoring live session", "통화를 다시 연결하는 중")
    val tapStart get() = t("Tap Start for full-duplex voice", "시작을 누르고 말해보세요")
    val emptyListening get() = t("Speak naturally. Live captions appear here.", "편하게 말해보세요. 대화가 여기에 표시돼요.")
    val emptyThinking get() = t("Waiting for response...", "답변을 기다리는 중")
    val emptyIdle get() = t(
        "Start a live session to see real-time captions and interrupt mid-reply.",
        "통화를 시작하면 대화가 실시간으로 표시되고, 답변 중에도 끼어들 수 있어요.",
    )
    val needsApproval get() = t("Needs your OK", "확인 필요")
    val needsAnswer get() = t("Needs your answer", "답변 필요")
    val answerInThread get() = t("Answer in the thread.", "스레드에서 답변해 주세요.")
    val approve get() = t("Approve", "승인")
    val decline get() = t("Decline", "거절")
    val send get() = t("Send", "보내기")
    val dontSend get() = t("Don't send", "보내지 않기")
    private val checking get() = t("Checking the result", "결과 확인 중")

    fun session(state: LiveVoiceV2SessionState): String = when (state) {
        LiveVoiceV2SessionState.IDLE -> t("Ready", "준비됨")
        LiveVoiceV2SessionState.CONNECTING -> t("Connecting", "연결 중")
        LiveVoiceV2SessionState.LISTENING -> t("Listening", "듣는 중")
        LiveVoiceV2SessionState.THINKING -> t("Thinking", "생각 중")
        LiveVoiceV2SessionState.SPEAKING -> t("Speaking", "말하는 중")
        LiveVoiceV2SessionState.RECONNECTING -> t("Reconnecting", "다시 연결 중")
        LiveVoiceV2SessionState.ERROR -> t("Disconnected", "연결 끊김")
    }

    /** The one line the minimized call has room for: what needs the person comes first. */
    fun callStatus(snapshot: LiveVoiceV2UiSnapshot): String = when {
        snapshot.workCards.any { it.needsApproval } && snapshot.isActive -> needsApproval
        snapshot.needsYou -> needsAnswer
        snapshot.sessionState == LiveVoiceV2SessionState.LISTENING && snapshot.isMuted -> micMuted
        snapshot.sessionState == LiveVoiceV2SessionState.LISTENING && snapshot.runningWork.isNotEmpty() -> t("Working", "작업 중")
        else -> session(snapshot.sessionState)
    }

    fun workState(card: LiveVoiceWorkCard): String = if (card.decision != null) checking else when (card.work.state) {
        LiveV2WorkState.PROPOSED, LiveV2WorkState.UNKNOWN -> checking
        LiveV2WorkState.NEEDS_CONFIRMATION -> needsApproval
        LiveV2WorkState.NEEDS_INPUT -> needsAnswer
        LiveV2WorkState.ACCEPTED -> t("Received", "접수됨")
        LiveV2WorkState.RUNNING -> t("Running", "실행 중")
        LiveV2WorkState.SUCCEEDED -> t("Finished", "완료됨")
        LiveV2WorkState.FAILED -> t("Failed", "실패")
        LiveV2WorkState.DECLINED, LiveV2WorkState.EXPIRED -> t("Declined", "거절됨")
        LiveV2WorkState.CANCELLED -> t("Cancelled", "취소됨")
    }

    /** The host names other work itself. A message to a thread reads as a sentence. */
    fun workTitle(card: LiveVoiceWorkCard): String {
        val work = card.work
        if (work.activity != LiveV2Activity.THREAD_SEND) return work.title
        val thread = work.threadLabel ?: t("this thread", "이 스레드")
        return when (work.state) {
            LiveV2WorkState.NEEDS_CONFIRMATION -> t("Send to $thread?", "‘$thread’에 보낼까요?")
            LiveV2WorkState.ACCEPTED -> t("Sent to $thread", "‘$thread’에 보냈어요")
            LiveV2WorkState.RUNNING, LiveV2WorkState.NEEDS_INPUT -> t("$thread is working", "‘$thread’ 작업 중")
            LiveV2WorkState.SUCCEEDED -> t("$thread finished", "‘$thread’ 완료됨")
            LiveV2WorkState.DECLINED, LiveV2WorkState.EXPIRED -> t("Not sent", "보내지 않았어요")
            // The host uses these both before delivery and for a delivered message whose turn ended badly.
            LiveV2WorkState.PROPOSED, LiveV2WorkState.UNKNOWN, LiveV2WorkState.FAILED, LiveV2WorkState.CANCELLED ->
                t("Message to $thread", "‘$thread’에 보내는 메시지")
        }
    }

    fun error(error: LiveVoiceV2Error): String = if (!ko) error.detail else when (error.code) {
        LiveV2ErrorCode.MIC_DENIED -> "마이크 권한이 꺼져 있어요."
        LiveV2ErrorCode.MIC_BUSY -> "다른 곳에서 마이크를 쓰고 있어요."
        LiveV2ErrorCode.HOST_OFFLINE -> "이 컴퓨터에 연결할 수 없어요."
        LiveV2ErrorCode.DISCONNECTED -> "통화가 끊겼어요. 대화 내용은 그대로 있어요."
        LiveV2ErrorCode.LIMIT -> "통화 시간 한도에 닿아 종료됐어요."
        LiveV2ErrorCode.HOST_OUTDATED -> "그 컴퓨터의 GOAT를 업데이트해야 라이브를 쓸 수 있어요."
        LiveV2ErrorCode.NOT_ALLOWED, LiveV2ErrorCode.REVOKED -> "이 휴대폰은 그 컴퓨터에서 음성을 쓸 수 없어요."
        else -> "통화를 시작하지 못했어요."
    }

    companion object {
        val English = LiveVoiceStrings(ko = false)
        val Korean = LiveVoiceStrings(ko = true)
    }
}

@Composable
internal fun liveVoiceStrings(): LiveVoiceStrings =
    if (GoatDateFormats.isKorean(LocalConfiguration.current.firstLocale)) LiveVoiceStrings.Korean else LiveVoiceStrings.English

private fun LiveV2Activity.icon(): ImageVector = when (this) {
    LiveV2Activity.THREAD_SEARCH -> Icons.Rounded.Search
    LiveV2Activity.THREAD_READ -> Icons.Rounded.Description
    LiveV2Activity.THREAD_SEND -> Icons.Rounded.ChatBubbleOutline
    LiveV2Activity.THREAD_DISPATCH -> Icons.Rounded.AccountTree
    LiveV2Activity.MCP_CALL -> Icons.Rounded.Power
    LiveV2Activity.COMPUTER_USE -> Icons.Rounded.AdsClick
    LiveV2Activity.BROWSER -> Icons.Rounded.Language
    LiveV2Activity.MEMORY -> Icons.AutoMirrored.Rounded.MenuBook
    LiveV2Activity.NOTICE -> Icons.Rounded.Check
    LiveV2Activity.TOOL -> Icons.Rounded.Build
}

/**
 * The words and the work of the call in one fixed budget. The overlay sits in the same column as the
 * thread composer, so an approval takes its height from the transcript and never from the composer.
 * A short window shrinks this part first, which keeps the call controls reachable.
 */
@Composable
internal fun LiveVoiceConversation(
    snapshot: LiveVoiceV2UiSnapshot,
    modifier: Modifier = Modifier,
    onOpenThread: ((threadId: String) -> Unit)? = null,
    onType: ((threadId: String?) -> Unit)? = null,
) {
    Column(
        modifier = modifier.fillMaxWidth().heightIn(max = ConversationMaxHeight),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        LiveVoiceTranscript(
            snapshot = snapshot,
            modifier = Modifier.weight(1f, fill = false).layout { measurable, constraints ->
                // A strip too low for one line of words is only noise beside a question.
                if (constraints.maxHeight < TranscriptMinHeight.roundToPx()) {
                    layout(constraints.minWidth, 0) {}
                } else {
                    val placeable = measurable.measure(constraints)
                    layout(placeable.width, placeable.height) { placeable.place(0, 0) }
                }
            },
            onOpenThread = onOpenThread,
        )
        LiveVoiceActiveWork(snapshot, onOpenThread, onType)
    }
}

private val ConversationMaxHeight = 220.dp
private val TranscriptMinHeight = 56.dp

/**
 * Questions and running tools, kept above the controls so an approval never scrolls out of sight.
 * Questions come first and only the newest running tool turns a spinner.
 */
@Composable
private fun LiveVoiceActiveWork(
    snapshot: LiveVoiceV2UiSnapshot,
    onOpenThread: ((threadId: String) -> Unit)?,
    onType: ((threadId: String?) -> Unit)?,
) {
    if (!snapshot.isActive) return
    val running = snapshot.runningWork
    val cards = snapshot.workCards.filter { it.isOpenRequest } + running
    if (cards.isEmpty()) return
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        cards.forEach { card ->
            LiveVoiceWorkCardRow(card, spinning = card === running.lastOrNull(), actions = snapshot.actions, onOpenThread, onType)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun LiveVoiceWorkCardRow(
    card: LiveVoiceWorkCard,
    spinning: Boolean,
    actions: LiveVoiceCallActions?,
    onOpenThread: ((threadId: String) -> Unit)? = null,
    onType: ((threadId: String?) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val strings = liveVoiceStrings()
    val work = card.work
    val failed = work.state == LiveV2WorkState.FAILED
    val word = strings.workState(card)
    val detail = when {
        work.state == LiveV2WorkState.NEEDS_INPUT -> strings.answerInThread
        else -> work.summary?.trim()?.takeIf { it.isNotEmpty() }
    }
    var expanded by remember(work.jobId) { mutableStateOf(false) }
    val threadId = card.threadToOpen.takeIf { onOpenThread != null }
    val foldable = !card.isOpenRequest && (detail != null || threadId != null)
    val open = expanded || card.isOpenRequest
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.SegmentedTrack),
        color = colors.groupedCard,
        border = BorderStroke(GoatLayout.HairlineWidth, colors.border),
    ) {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .then(
                        if (foldable) Modifier.clickable(role = Role.Button) { expanded = !expanded } else Modifier,
                    )
                    .semantics(mergeDescendants = true) { stateDescription = word }
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(work.activity.icon(), null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
                Text(
                    text = strings.workTitle(card),
                    style = LiveVoiceV2OverlayTokens.ControlLabelStyle,
                    color = if (failed) colors.danger else colors.foreground,
                    maxLines = if (open) 3 else 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (card.isOpenRequest) {
                    Box(Modifier.size(6.dp).clip(CircleShape).background(colors.attention))
                }
                when {
                    card.isRunning && spinning ->
                        CircularProgressIndicator(Modifier.size(16.dp), color = colors.foregroundMuted, strokeWidth = 2.dp)
                    work.state == LiveV2WorkState.SUCCEEDED ->
                        Icon(Icons.Rounded.Check, null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
                    failed ->
                        Icon(Icons.Rounded.ErrorOutline, null, tint = colors.danger, modifier = Modifier.size(16.dp))
                    else -> Text(word, style = LiveVoiceV2OverlayTokens.SubtitleStyle, color = colors.foregroundMuted, maxLines = 1)
                }
                if (foldable) {
                    Icon(
                        if (open) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                        null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            if (open && detail != null) {
                Text(
                    text = detail,
                    style = LiveVoiceV2OverlayTokens.ErrorBodyStyle,
                    color = if (card.isOpenRequest) colors.foreground else colors.foregroundMuted,
                    modifier = Modifier.padding(start = 12.dp, end = 12.dp, bottom = 10.dp),
                )
            }
            val requestId = work.requestId?.takeIf { card.canDecline && actions != null }
            val answersByTyping = work.state == LiveV2WorkState.NEEDS_INPUT && onType != null
            if (open && (threadId != null || answersByTyping || requestId != null)) {
                FlowRow(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                ) {
                    // The card and a quiet button share their fill, so the button takes the overlay's.
                    if (threadId != null) {
                        OverlayPillButton(
                            label = stringResource(R.string.b22_voice_open_thread),
                            icon = null,
                            prominent = false,
                            quietContainer = colors.card,
                            onClick = { onOpenThread?.invoke(threadId) },
                        )
                    }
                    if (answersByTyping) {
                        OverlayPillButton(
                            label = stringResource(R.string.b22_voice_type),
                            icon = null,
                            prominent = false,
                            quietContainer = colors.card,
                            onClick = { onType?.invoke(card.threadToOpen) },
                        )
                    }
                    if (requestId != null && actions != null) DecisionButtons(card, requestId, actions)
                }
            }
        }
    }
}

@Composable
private fun DecisionButtons(card: LiveVoiceWorkCard, requestId: String, actions: LiveVoiceCallActions) {
    val strings = liveVoiceStrings()
    val sends = card.work.activity == LiveV2Activity.THREAD_SEND
    OverlayPillButton(
        label = if (sends) strings.dontSend else strings.decline,
        icon = null,
        prominent = false,
        quietContainer = GoatTheme.colors.card,
        onClick = { actions.decide(requestId, false) },
    )
    if (card.canApprove) {
        OverlayPillButton(
            label = if (sends) strings.send else strings.approve,
            icon = null,
            prominent = true,
            onClick = { actions.decide(requestId, true) },
        )
    }
}

private sealed interface LiveVoiceTranscriptItem {
    val firstSeq: Long
    val key: String

    data class Caption(val item: LiveVoiceV2CaptionItem) : LiveVoiceTranscriptItem {
        override val firstSeq get() = item.firstSeq
        override val key get() = "caption:${item.turnId}:${item.segmentId}"
    }

    data class Work(val card: LiveVoiceWorkCard) : LiveVoiceTranscriptItem {
        override val firstSeq get() = card.firstSeq
        override val key get() = "work:${card.work.jobId}"
    }
}

/**
 * What was said and what got done, in order. It follows the latest words while the person is at the
 * end and stays still once they scroll away, with a pill that brings them back (RN `LiveTranscriptList.tsx`).
 */
@Composable
internal fun LiveVoiceTranscript(
    snapshot: LiveVoiceV2UiSnapshot,
    modifier: Modifier = Modifier,
    onOpenThread: ((threadId: String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val strings = liveVoiceStrings()
    val rows = remember(snapshot.captions, snapshot.workCards, snapshot.isActive) {
        val settled = snapshot.workCards.filterNot { snapshot.isActive && (it.isOpenRequest || it.isRunning) }
        (snapshot.captions.map(LiveVoiceTranscriptItem::Caption) + settled.map(LiveVoiceTranscriptItem::Work))
            .sortedBy { it.firstSeq }
    }
    if (rows.isEmpty()) {
        Box(
            modifier = modifier.fillMaxWidth().heightIn(min = 72.dp).padding(vertical = 8.dp),
            contentAlignment = Alignment.CenterStart,
        ) {
            Text(
                text = when (snapshot.sessionState) {
                    LiveVoiceV2SessionState.LISTENING -> strings.emptyListening
                    LiveVoiceV2SessionState.THINKING -> strings.emptyThinking
                    else -> strings.emptyIdle
                },
                style = LiveVoiceV2OverlayTokens.CaptionBodyStyle,
                color = colors.foregroundMuted,
            )
        }
        return
    }

    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val currentRows by rememberUpdatedState(rows)
    var following by remember { mutableStateOf(true) }
    var pinning by remember { mutableStateOf(false) }
    suspend fun pinToEnd() {
        pinning = true
        try {
            // The large offset is clamped to the end, so a row taller than the list still shows its last line.
            listState.scrollToItem((listState.layoutInfo.totalItemsCount - 1).coerceAtLeast(0), END_SCROLL_OFFSET)
        } finally {
            pinning = false
        }
    }
    LaunchedEffect(listState) {
        // New words and a question that takes height from the list both move the end.
        snapshotFlow { Triple(currentRows, listState.layoutInfo.totalItemsCount, listState.layoutInfo.viewportSize.height) }
            // A finger on the list cancels the scroll. collectLatest loses only that one scroll, not the following.
            .collectLatest { if (following) pinToEnd() }
    }
    LaunchedEffect(listState) {
        snapshotFlow { (listState.isScrollInProgress && !pinning) to listState.canScrollForward }
            .collect { (scrolledByPerson, behind) ->
                if (!behind) following = true else if (scrolledByPerson) following = false
            }
    }
    Box(modifier = modifier.fillMaxWidth()) {
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxWidth().heightIn(min = 72.dp, max = 220.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(items = rows, key = { it.key }) { row ->
                when (row) {
                    is LiveVoiceTranscriptItem.Caption -> LiveVoiceCaptionRow(row.item)
                    is LiveVoiceTranscriptItem.Work -> LiveVoiceWorkCardRow(row.card, spinning = false, actions = null, onOpenThread)
                }
            }
        }
        if (!following) {
            Box(Modifier.align(Alignment.BottomCenter)) {
                OverlayPillButton(
                    label = strings.jumpToLatest,
                    icon = null,
                    prominent = true,
                    onClick = {
                        following = true
                        scope.launch { pinToEnd() }
                    },
                )
            }
        }
    }
}

private const val END_SCROLL_OFFSET = 100_000

@Composable
private fun LiveVoiceCaptionRow(item: LiveVoiceV2CaptionItem) {
    val colors = GoatTheme.colors
    val strings = liveVoiceStrings()
    val fromPerson = item.role == LiveV2Role.USER
    val suffix = when {
        item.interrupted -> " \u00B7 ${strings.interrupted}"
        !item.isFinal -> " \u00B7 ${strings.live}"
        else -> ""
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(GoatRadius.SegmentedTrack))
            .background(if (fromPerson) colors.groupedCard else colors.screen)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = (if (fromPerson) strings.you else "GOAT") + suffix,
            style = LiveVoiceV2OverlayTokens.CaptionRoleStyle,
            color = colors.foregroundMuted,
        )
        Text(text = item.text, style = LiveVoiceV2OverlayTokens.CaptionBodyStyle, color = colors.foreground)
    }
}
