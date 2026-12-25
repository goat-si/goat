package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Unsent words of a bot chat (iOS `GoatBotDraft.swift`). They are kept in the app's draft store under the computer, the bot and the
 * chat, so another tab, another bot or a restart neither loses them nor shows them in the wrong chat. Removing the computer
 * removes them with its thread drafts. Files are kept only while the app runs.
 */
internal class GoatBotDrafts(
    private val store: ThreadDraftStore,
    private val scope: CoroutineScope,
    private val update: ((GoatBotFullUiState) -> GoatBotFullUiState) -> Unit,
) {
    private val attachments = HashMap<String, List<GoatBotDraftAttachment>>()
    private var openKey: String? = null
    private var following: Job? = null

    /** The box and the stored words when they last agreed. Other stored words come from another screen of the same chat. */
    private var agreed = ""

    fun textOf(key: String): String = store.get(key).draftText

    /** [next] with the words of the chat it shows, when that is another chat than in [prev]. */
    fun follow(prev: GoatBotFullUiState, next: GoatBotFullUiState): GoatBotFullUiState {
        val from = prev.snapshot?.draftKey
        val to = next.snapshot?.draftKey ?: return next
        if (from == to) {
            // The change of a queued message ended, so the draft from before it is back.
            val endsEdit = prev.editingQueuedId != null && next.editingQueuedId == null && next.composerText.isEmpty()
            return if (endsEdit) next.copy(composerText = textOf(to), composerTarget = targetOf(to)) else next
        }
        // Words typed before the chat was known, or before its tab was, go on in it.
        val hasWork = next.composerText.isNotEmpty() || next.attachments.isNotEmpty() || next.editingQueuedId != null
        if (hasWork && prev.snapshot.isSameChatAs(next.snapshot)) return next
        return next.copy(
            composerText = textOf(to),
            composerTarget = targetOf(to),
            attachments = attachments[to].orEmpty(),
            editingQueuedId = null,
            editingQueuedThreadId = null,
        )
    }

    /** Keeps what [state] has in the box. The text of a queued message that is being changed is not a draft. */
    fun save(prev: GoatBotFullUiState, state: GoatBotFullUiState) {
        val key = state.snapshot?.draftKey ?: return
        val left = prev.snapshot?.draftKey
        if (left != null && left != key && prev.snapshot.isSameChatAs(state.snapshot)) forget(left)
        if (state.editingQueuedId == null) {
            agreed = state.composerText
            write(key, state.composerText, state.composerTarget)
            if (state.attachments.isEmpty()) attachments.remove(key) else attachments[key] = state.attachments
        }
        if (key != openKey) watch(key)
    }

    /** Words for a chat that may no longer be the one on screen, such as the end of a dictation. False when it is on screen. */
    fun saveElsewhere(key: String?, open: GoatBotFullUiState, text: String): Boolean {
        if (key == null || key == open.snapshot?.draftKey) return false
        write(key, text, targetOf(key))
        return true
    }

    /** The message of [key] went out. Words that were typed meanwhile stay. */
    fun sent(key: String?, text: String) {
        if (key != null && textOf(key) == text) forget(key)
    }

    private fun forget(key: String) {
        write(key, "", null)
        attachments.remove(key)
    }

    private fun write(key: String, text: String, target: GoatBotComposerTarget?) {
        put(key, text)
        put(key + RECIPIENT, target?.takeIf { text.isNotEmpty() }?.let { it.botId + "\n" + it.name }.orEmpty())
    }

    private fun put(key: String, text: String) {
        if (store.get(key).draftText == text) return
        store.mutate(key) { it.copy(draftText = text, draftRevision = it.draftRevision + 1L) }
    }

    private fun targetOf(key: String): GoatBotComposerTarget? {
        val (botId, name) = store.get(key + RECIPIENT).draftText.split("\n", limit = 2).takeIf { it.size == 2 } ?: return null
        return GoatBotComposerTarget(botId, name)
    }

    /** The same chat can be open on another screen. A box that nobody typed in since then follows, so sent words are not offered again. */
    private fun watch(key: String) {
        openKey = key
        following?.cancel()
        following = scope.launch {
            store.observe(key).map { it.draftText }.distinctUntilChanged().collect { stored ->
                if (stored == agreed) return@collect
                val box = agreed
                update { state ->
                    if (state.snapshot?.draftKey != key || state.editingQueuedId != null || state.composerText != box) state
                    else state.copy(composerText = stored, composerTarget = targetOf(key))
                }
            }
        }
    }

    companion object {
        private const val RECIPIENT = ":to"

        /** The demo and the tests that show it leave nothing on the phone. */
        fun storeFor(client: GoatCoreClient): ThreadDraftStore =
            if (client is PreviewGoatCoreClient) ThreadDraftStore(persistence = null) else ThreadDraftStore.forProcess()
    }
}

/** The state after the person typed [text]. Nothing else on screen depends on it, so the rows are not built again. */
internal fun GoatBotFullUiState.typed(text: String): GoatBotFullUiState {
    if (composerText == text) return this
    val snap = snapshot
    val ready = snap?.isOnline == true && snap.refusedBy == null && snap.availability == GoatBotAvailability.READY
    val hasDraft = text.isNotBlank() || attachments.isNotEmpty()
    return copy(
        composerText = text,
        canSubmit = (ready || snap?.keepsUnsent(text, attachments.size) == true) && GoatBotComposerRules.canSubmit(text, attachments.size, true),
        showsStopAction = !hasDraft && !snap?.activeRunId.isNullOrBlank(),
    )
}

/** Where the words of this chat are kept. Null without a chat. "bot-chat" keeps it apart from the same chat opened as a thread. */
internal val GoatBotFullSnapshot.draftKey: String?
    get() {
        val environment = environmentId?.takeIf { it.isNotBlank() } ?: return null
        val chat = activeChatTabId?.takeIf { it.isNotBlank() } ?: activeThreadId?.takeIf { it.isNotBlank() } ?: return null
        return HostScopedThreadId.format(environment, "bot-chat:${botId.orEmpty()}:$chat")
    }

/** A chat that only just got its thread or its tab is still the same chat. */
private fun GoatBotFullSnapshot?.isSameChatAs(other: GoatBotFullSnapshot?): Boolean {
    if (this == null || draftKey == null) return true
    if (other == null || environmentId != other.environmentId) return false
    return activeThreadId?.takeIf { it.isNotBlank() } != null && activeThreadId == other.activeThreadId
}
