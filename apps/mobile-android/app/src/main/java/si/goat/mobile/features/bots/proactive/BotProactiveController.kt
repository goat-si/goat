package si.goat.mobile.features.bots.proactive

import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefing
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefingItem
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraft
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraftChallenge
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.settings.M4CResult

/** packages/goat2-client/src/proactive.ts ProactiveSnoozePreset. */
enum class BotSnoozePreset {
    ONE_HOUR,
    FOUR_HOURS,
    TOMORROW_MORNING,
    ;

    fun untilMs(nowMs: Long, zone: ZoneId): Long = when (this) {
        ONE_HOUR -> nowMs + 3_600_000L
        FOUR_HOURS -> nowMs + 4 * 3_600_000L
        TOMORROW_MORNING -> Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate().plusDays(1).atTime(8, 30).atZone(zone).toInstant().toEpochMilli()
    }
}

/** The open review of one draft reply. Nothing is sent before the person taps Send with a live [challenge]. */
data class BotDraftReview(
    val item: GoatBotProactiveBriefingItem,
    val draftId: String,
    val draft: GoatBotProactiveDraft?,
    val text: String,
    val preparing: Boolean = true,
    val sending: Boolean = false,
    val challenge: GoatBotProactiveDraftChallenge? = null,
    val error: String? = null,
) {
    val canSend: Boolean get() = !preparing && !sending && challenge != null && text.isNotBlank()

    /** The approval check failed, so Send stays off until it is read again. */
    val needsCheck: Boolean get() = !preparing && !sending && challenge == null
}

data class BotProactiveUiState(
    val busy: Boolean = false,
    val error: String? = null,
    val review: BotDraftReview? = null,
    /** Snoozed and muted items by briefing. */
    val hidden: Map<String, Set<String>> = emptyMap(),
)

/**
 * The briefing the chat shows: the newest unread one of this bot, without its [hidden] items. One whose items are all
 * hidden is skipped. The host calls the main bot goat, older clients main.
 */
fun unreadBriefing(state: GoatBotProactiveState, botId: String?, hidden: Map<String, Set<String>> = emptyMap()): GoatBotProactiveBriefing? {
    val main = setOf("goat", "main")
    return state.briefings.firstNotNullOfOrNull { briefing ->
        val ours = briefing.botId == null || briefing.botId == botId || (briefing.botId in main && botId in main)
        if (!briefing.unread || !ours) return@firstNotNullOfOrNull null
        val items = briefing.items.filterNot { it.causeKey in hidden[briefing.id].orEmpty() }
        briefing.copy(items = items).takeIf { items.isNotEmpty() || briefing.items.isEmpty() }
    }
}

/** A draft that was sent or thrown away offers no reply any more. */
fun canReply(item: GoatBotProactiveBriefingItem, state: GoatBotProactiveState): Boolean =
    item.draftId != null && state.drafts.firstOrNull { it.id == item.draftId }?.status !in setOf("sent", "discarded")

/** Reads and answers the bot's briefings (MobileProactiveBriefingCard.tsx). [apply] puts a new state on the chat's snapshot. */
class BotProactiveController(
    private val service: GoatBotFullService,
    private val scope: CoroutineScope,
    private val clock: () -> Long,
    private val zone: ZoneId,
    private val apply: (GoatBotProactiveState) -> Unit,
) {
    private val _state = MutableStateFlow(BotProactiveUiState(hidden = BotBriefingHiddenItems.all()))
    val state: StateFlow<BotProactiveUiState> = _state.asStateFlow()

    /** Reads the briefings. An older host does not know them, so a failed read stays silent. */
    fun refresh() {
        scope.launch { reload() }
    }

    private suspend fun reload() {
        (service.loadProactiveBriefings() as? M4CResult.Success)?.let { apply(it.value) }
    }

    fun dismiss(briefing: GoatBotProactiveBriefing) = act { service.dismissProactiveBriefing(briefing.id) }

    fun snooze(briefing: GoatBotProactiveBriefing, item: GoatBotProactiveBriefingItem, preset: BotSnoozePreset) = act({ hide(briefing, listOf(item)) }) {
        service.snoozeProactiveItem(item.causeKey, preset.untilMs(clock(), zone))
    }

    /** Mutes the source, so every item of [briefing] that came from it goes. */
    fun mute(briefing: GoatBotProactiveBriefing, item: GoatBotProactiveBriefingItem) {
        val kind = item.sourceKind ?: return
        val sourceId = item.muteSourceId ?: return
        act({ hide(briefing, briefing.items.filter { it.muteSourceId == sourceId }) }) { service.muteProactiveSource(kind, sourceId, muted = true) }
    }

    private fun hide(briefing: GoatBotProactiveBriefing, items: List<GoatBotProactiveBriefingItem>) {
        val hidden = BotBriefingHiddenItems.hide(briefing.id, items.map { it.causeKey })
        _state.update { it.copy(hidden = hidden) }
    }

    fun markRead(briefing: GoatBotProactiveBriefing) = act { service.markProactiveBriefingRead(briefing.id) }

    fun reportError(message: String) = _state.update { it.copy(error = message) }

    private fun act(onDone: () -> Unit = {}, call: suspend () -> M4CResult<GoatBotProactiveState>) {
        if (_state.value.busy) return
        _state.update { it.copy(busy = true, error = null) }
        scope.launch {
            try {
                when (val result = call()) {
                    is M4CResult.Failure -> _state.update { it.copy(error = result.error.message) }
                    // The answer carries only the status, so the briefings are read again.
                    is M4CResult.Success -> {
                        onDone()
                        reload()
                    }
                }
            } finally {
                _state.update { it.copy(busy = false) }
            }
        }
    }

    fun openReview(item: GoatBotProactiveBriefingItem, drafts: List<GoatBotProactiveDraft>) {
        val draftId = item.draftId ?: return
        val draft = drafts.firstOrNull { it.id == draftId }
        _state.update { it.copy(error = null, review = BotDraftReview(item, draftId, draft, draft?.draftText.orEmpty())) }
        scope.launch { prepare(draftId, keepError = null) }
    }

    /** Asks for a one-time approval of this draft. A refused send spends it, so [keepError] stays while a new one is read. */
    private suspend fun prepare(draftId: String, keepError: String?) {
        val result = service.prepareProactiveDraftSend(draftId)
        editReview(draftId) { review ->
            when (result) {
                is M4CResult.Failure -> review.copy(preparing = false, challenge = null, error = keepError ?: result.error.message)
                is M4CResult.Success -> review.copy(preparing = false, challenge = result.value, error = keepError)
            }
        }
    }

    fun checkAgain() {
        val review = _state.value.review?.takeIf { it.needsCheck } ?: return
        editReview(review.draftId) { it.copy(preparing = true, error = null) }
        scope.launch { prepare(review.draftId, keepError = null) }
    }

    fun editReviewText(text: String) = _state.update { state ->
        state.copy(review = state.review?.let { if (it.sending) it else it.copy(text = text) })
    }

    fun closeReview() = _state.update { if (it.review?.sending == true) it else it.copy(review = null) }

    fun sendReview() {
        val review = _state.value.review?.takeIf { it.canSend } ?: return
        val challenge = review.challenge ?: return
        val sent = review.text.trim()
        settle(review, onRefused = { message -> prepare(review.draftId, keepError = message) }) {
            service.sendProactiveDraftConfirmed(review.draftId, challenge.approvalNonce, challenge.channelId, challenge.threadTs, sent)
        }
    }

    fun discardReview() {
        val review = _state.value.review?.takeIf { !it.sending } ?: return
        settle(review, onRefused = {}) { service.discardProactiveDraft(review.draftId) }
    }

    private fun settle(
        review: BotDraftReview,
        onRefused: suspend (String) -> Unit,
        call: suspend () -> M4CResult<GoatBotProactiveState>,
    ) {
        editReview(review.draftId) { it.copy(sending = true, error = null) }
        scope.launch {
            when (val result = call()) {
                is M4CResult.Failure -> {
                    editReview(review.draftId) { it.copy(sending = false, error = result.error.message) }
                    onRefused(result.error.message)
                }
                is M4CResult.Success -> {
                    apply(result.value)
                    _state.update { state -> if (state.review?.draftId == review.draftId) state.copy(review = null) else state }
                    reload()
                }
            }
        }
    }

    private fun editReview(draftId: String, change: (BotDraftReview) -> BotDraftReview) = _state.update { state ->
        state.copy(review = state.review?.let { if (it.draftId == draftId) change(it) else it })
    }
}
