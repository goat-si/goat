package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.detail.ThreadDraftHandOver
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

    /** Keys of a chat from before it had a tab, or since it lost it, with the key it has now. */
    private val moved = HashMap<String, String>()

    /** Text, and the other bot it is for. */
    private data class Words(val text: String, val target: GoatBotComposerTarget?)

    /** The box and the stored words when they last agreed. Other stored words come from another screen of the same chat. */
    private var agreed = Words("", null)

    private val GoatBotFullUiState.words: Words get() = Words(composerText, composerTarget.takeIf { composerText.isNotEmpty() })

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
        if (hasWork && prev.snapshot.isSameChatAs(next.snapshot)) {
            val stored = textOf(to)
            if (next.editingQueuedId != null || stored.isBlank() || stored == next.composerText) return next
            // The chat has unsent words from earlier, so both stay.
            return next.copy(
                composerText = joined(stored, next.composerText),
                composerTarget = next.composerTarget ?: targetOf(to),
                attachments = (attachments[to].orEmpty() + next.attachments).distinctBy { it.id },
            )
        }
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
        if (left != null && left != key && prev.snapshot.isSameChatAs(state.snapshot)) {
            forget(left)
            moved[left] = key
        }
        moved.remove(key)
        if (state.editingQueuedId == null) {
            if (key != openKey) agreed = stored(key)
            // A box nobody changed is not written, or it would undo what another screen of this chat just saved.
            if (state.words != agreed) {
                agreed = state.words
                write(key, agreed)
            }
            if (state.attachments.isEmpty()) attachments.remove(key) else attachments[key] = state.attachments
        }
        if (key != openKey) watch(key)
    }

    /** Words for a chat that may no longer be the one on screen, such as the end of a dictation. False when it is on screen. */
    fun saveElsewhere(key: String?, open: GoatBotFullUiState, text: String): Boolean {
        if (key == null || isOf(key, open)) return false
        newestKey(key).let { write(it, Words(text, targetOf(it))) }
        return true
    }

    /** Puts [text] of a message that was taken back into the box of its chat, or beside its draft when another chat is open by now. */
    fun giveBack(key: String?, text: String, target: GoatBotComposerTarget?) {
        var isShown = false
        update { state ->
            isShown = key == null || (isOf(key, state) && state.editingQueuedId == null)
            if (!isShown) state
            else state.copy(composerText = joined(state.composerText, text), composerTarget = target ?: state.composerTarget, actionErrorMessage = null)
        }
        if (!isShown && key != null) newestKey(key).let { write(it, Words(joined(textOf(it), text), target ?: targetOf(it))) }
    }

    /**
     * Sends [text] of [key]. The saved copy goes as soon as the outbox holds the message, so a restart does not offer sent words
     * again. When it went out the draft goes too, whichever chat is open by then. Words typed since the tap stay.
     */
    suspend fun <T> sending(key: String?, text: String, files: List<GoatBotDraftAttachment>, send: suspend () -> M4CResult<T>): M4CResult<T> {
        val reservation = key?.takeIf { textOf(it) == text }?.let(store::tryReserveSend)
        val handOver = reservation?.let { ThreadDraftHandOver(store, key, it) }
        var result: M4CResult<T>? = null
        try {
            return (if (handOver == null) send() else withContext(handOver) { send() }).also { result = it }
        } finally {
            val isGone = result?.let { it is M4CResult.Success } ?: (handOver?.isAccepted == true)
            if (reservation != null) store.finishSend(key, reservation, clearDraftIfUnchanged = isGone)
            if (isGone && key != null) attachments[key]?.let { kept -> attachments[key] = kept.filterNot { file -> files.any { it.id == file.id } } }
        }
    }

    private fun isOf(key: String, state: GoatBotFullUiState): Boolean = state.snapshot?.draftKey.let { it != null && (it == key || it == newestKey(key)) }

    /** The key that the chat of [key] has by now. */
    private fun newestKey(key: String): String = generateSequence(key) { moved[it] }.last()

    private fun joined(draft: String, text: String): String = when {
        draft.isBlank() -> text
        text.isBlank() -> draft
        else -> draft.trimEnd() + "\n\n" + text
    }

    private fun forget(key: String) {
        write(key, Words("", null))
        attachments.remove(key)
    }

    private fun stored(key: String) = Words(textOf(key), targetOf(key))

    /** One change for both, because a screen of this chat reads them as soon as either is new. */
    private fun write(key: String, words: Words) {
        if (stored(key) == words) return
        val recipient = words.target?.takeIf { words.text.isNotEmpty() }?.let { it.botId + "\n" + it.name }.orEmpty()
        store.mutate(key) {
            it.copy(draftText = words.text, recipient = recipient, draftRevision = if (it.draftText == words.text) it.draftRevision else it.draftRevision + 1L)
        }
    }

    private fun targetOf(key: String): GoatBotComposerTarget? {
        val entry = store.get(key).takeIf { it.draftText.isNotEmpty() } ?: return null
        val (botId, name) = entry.recipient.split("\n", limit = 2).takeIf { it.size == 2 } ?: return null
        return GoatBotComposerTarget(botId, name)
    }

    /** The same chat can be open on another screen. A box that nobody typed in since then follows, so sent words are not offered again. */
    private fun watch(key: String) {
        openKey = key
        following?.cancel()
        following = scope.launch {
            store.observe(key).map { it.draftText to it.recipient }.distinctUntilChanged().collect {
                val now = stored(key)
                val box = agreed
                if (now == box) return@collect
                update { state ->
                    if (state.snapshot?.draftKey != key || state.editingQueuedId != null || state.words != box) state
                    else state.copy(composerText = now.text, composerTarget = now.target)
                }
            }
        }
    }

    companion object {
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

/**
 * Where the words of this chat are kept. Null without a chat. "bot-chat" keeps it apart from the same chat opened as a thread.
 * A chat that was closed on another device stays on screen while the first tab counts as the open one, so a tab counts only for its own thread.
 */
internal val GoatBotFullSnapshot.draftKey: String?
    get() {
        val environment = environmentId?.takeIf { it.isNotBlank() } ?: return null
        val thread = activeThreadId?.takeIf { it.isNotBlank() }
        val tab = activeChatTabId?.takeIf { id -> id.isNotBlank() && (thread == null || chatTabs.none { it.tabId == id && it.threadId != thread }) }
        val chat = tab ?: thread ?: return null
        return HostScopedThreadId.format(environment, "bot-chat:${botId.orEmpty()}:$chat")
    }

/** A chat that only just got its thread or its tab is still the same chat. */
private fun GoatBotFullSnapshot?.isSameChatAs(other: GoatBotFullSnapshot?): Boolean {
    if (this == null || draftKey == null) return true
    if (other == null || environmentId != other.environmentId) return false
    return activeThreadId?.takeIf { it.isNotBlank() } != null && activeThreadId == other.activeThreadId
}
