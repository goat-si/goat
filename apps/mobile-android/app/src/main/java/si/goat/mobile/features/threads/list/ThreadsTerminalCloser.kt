package si.goat.mobile.features.threads.list

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfacesTerminal
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.terminal.TerminalKey
import si.goat.mobile.features.devtools.terminal.hasEnded
import si.goat.mobile.features.devtools.terminal.terminalAccess
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/** Every computer has its own t1, so a row is named by its computer too. */
internal val ThreadsTerminalSummary.key: TerminalKey get() = TerminalKey(environmentId, sessionId)

/** A terminal that still runs, comes back, or waits for the person. Closing it stops something, so the app asks first. */
internal val ThreadsTerminalSummary.asksBeforeClose: Boolean
    get() = needsYou || programState == "blocked" || !status.hasEnded

/** Its program is over for good. A lost connection does not count: the shell may still be there. */
internal val ThreadsTerminalSummary.hasExited: Boolean
    get() = !needsYou && (status == TerminalStatus.EXITED || status == TerminalStatus.CLOSED)

internal sealed interface TerminalCloseQuestion {
    data class Running(val key: TerminalKey, val name: String) : TerminalCloseQuestion
    data class Exited(val keys: Set<TerminalKey>, val environmentIds: List<String>) : TerminalCloseQuestion
}

internal sealed interface TerminalCloseNotice {
    data class NotAllowed(val environmentId: String) : TerminalCloseNotice
    data class Failed(val key: TerminalKey, val name: String, val reason: String) : TerminalCloseNotice
    data class SomeFailed(val keys: Set<TerminalKey>) : TerminalCloseNotice
}

internal data class TerminalCloseState(
    val question: TerminalCloseQuestion? = null,
    val notice: TerminalCloseNotice? = null,
    /** Rows whose close is under way. They leave the list and the count at once, and come back when the close fails. */
    val closing: Set<TerminalKey> = emptySet(),
)

/**
 * Closes terminals from the list on the Threads tab. Each request takes the computer, the thread and the number from the
 * row itself. What a row says is read again when the person taps and when they confirm, because a terminal can start again.
 */
internal class ThreadsTerminalCloser(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val roster: () -> List<ThreadsTerminalSummary>,
    /** For clients whose list does not change by itself. */
    private val onClosed: (TerminalKey) -> Unit,
) {
    private val terminals: ThreadsTerminalClient? = coreClient as? ThreadsTerminalClient
    private val _state = MutableStateFlow(TerminalCloseState())
    val state: StateFlow<TerminalCloseState> = _state.asStateFlow()

    private fun current(key: TerminalKey): ThreadsTerminalSummary? = roster().firstOrNull { it.key == key }
    private suspend fun allowed(environmentId: String): Boolean = coreClient.terminalAccess(environmentId).first().canOperate

    /** [name] is what the row is called on screen. */
    fun request(key: TerminalKey, name: String) {
        scope.launch {
            val row = current(key)?.takeIf { key !in _state.value.closing } ?: return@launch
            when {
                !allowed(key.environmentId) -> _state.update { it.copy(notice = TerminalCloseNotice.NotAllowed(key.environmentId)) }
                row.asksBeforeClose -> _state.update { it.copy(question = TerminalCloseQuestion.Running(key, name), notice = null) }
                else -> close(setOf(key), name)
            }
        }
    }

    /** [shown] are the rows of the machines in view. */
    fun requestExited(shown: List<ThreadsTerminalSummary>) {
        scope.launch {
            val exited = shown.filter { it.hasExited }
            val open = exited.filter { allowed(it.environmentId) }
            if (open.isEmpty()) {
                exited.firstOrNull()?.let { row -> _state.update { it.copy(notice = TerminalCloseNotice.NotAllowed(row.environmentId)) } }
                return@launch
            }
            val question = TerminalCloseQuestion.Exited(open.mapTo(LinkedHashSet()) { it.key }, open.map { it.environmentId }.distinct())
            _state.update { it.copy(question = question, notice = null) }
        }
    }

    fun confirm() {
        val question = _state.value.question ?: return
        _state.update { it.copy(question = null) }
        scope.launch {
            when (question) {
                is TerminalCloseQuestion.Running -> close(setOf(question.key), question.name)
                is TerminalCloseQuestion.Exited -> close(question.keys.filterTo(LinkedHashSet()) { current(it)?.hasExited == true })
            }
        }
    }

    fun cancel() = _state.update { it.copy(question = null) }
    fun dismissNotice() = _state.update { it.copy(notice = null) }

    fun retry() {
        val notice = _state.value.notice ?: return
        dismissNotice()
        when (notice) {
            is TerminalCloseNotice.NotAllowed -> Unit
            is TerminalCloseNotice.Failed -> request(notice.key, notice.name)
            is TerminalCloseNotice.SomeFailed -> scope.launch { close(notice.keys.filterTo(LinkedHashSet()) { current(it)?.hasExited == true }) }
        }
    }

    private suspend fun close(keys: Set<TerminalKey>, name: String? = null) {
        val rows = keys.filterNot { it in _state.value.closing }.mapNotNull(::current)
        if (rows.isEmpty()) return
        val claimed = rows.mapTo(LinkedHashSet()) { it.key }
        _state.update { it.copy(closing = it.closing + claimed, notice = null) }
        val refused = LinkedHashMap<TerminalKey, String>()
        try {
            val permits = Semaphore(MAX_AT_ONCE)
            coroutineScope {
                rows.map { row -> async { permits.withPermit { row.key to closeOne(row) } } }.awaitAll()
            }.forEach { (key, problem) -> if (problem != null) refused[key] = problem }
        } finally {
            _state.update { it.copy(closing = it.closing - claimed) }
        }
        if (refused.isEmpty()) return
        val single = refused.entries.first()
        val notice = if (name != null) TerminalCloseNotice.Failed(single.key, name, single.value) else TerminalCloseNotice.SomeFailed(refused.keys)
        _state.update { it.copy(notice = notice) }
    }

    /** Null when the terminal is gone, else what to tell the person. */
    private suspend fun closeOne(row: ThreadsTerminalSummary): String? = try {
        when (val result = terminals?.closeTerminal(row.environmentId, row.threadId, row.sessionId)) {
            null -> ""
            is CoreValueResult.Success -> { onClosed(row.key); null }
            // The terminal's own screen is closing it already.
            is CoreValueResult.Failure -> result.message.takeIf { result.errorCode != LiveGoatCoreClientDevSurfacesTerminal.CLOSE_UNDER_WAY }
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        error.message.orEmpty()
    }

    private companion object {
        const val MAX_AT_ONCE = 4
    }
}
