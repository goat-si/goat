package si.goat.mobile.features.devtools.terminal

import si.goat.mobile.R
import androidx.annotation.StringRes
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus

sealed interface TerminalLoadState {
    data object Idle : TerminalLoadState
    data object Loading : TerminalLoadState
    data class Loaded(val snapshot: TerminalSnapshot) : TerminalLoadState
    data class Failed(val message: String) : TerminalLoadState
}

enum class TerminalQuickKey(
    val label: String,
    val sequence: String,
    /** The spoken name, when the language decides it. */
    @StringRes internal val nameRes: Int?,
    internal val spokenName: String = label,
) {
    CTRL_C("Ctrl+C", "\u0003", null),
    TAB("tab", "\t", R.string.b25_a4_key_tab),
    ESCAPE("esc", "\u001B", R.string.b25_a4_key_escape),
    ARROW_UP("↑", "\u001B[A", R.string.b25_a4_key_up),
    ARROW_DOWN("↓", "\u001B[B", R.string.b25_a4_key_down),
    ARROW_LEFT("←", "\u001B[D", R.string.b25_a4_key_left),
    ARROW_RIGHT("→", "\u001B[C", R.string.b25_a4_key_right),
    TILDE("~", "~", R.string.b25_a4_key_tilde),
    PIPE("|", "|", R.string.b25_a4_key_pipe),
    SLASH("/", "/", R.string.b25_a4_key_slash),
    DASH("-", "-", R.string.b25_a4_key_dash),
    HOME("home", "\u001B[H", null, "Home"),
    END("end", "\u001B[F", null, "End"),
    PAGE_UP("pgup", "\u001B[5~", null, "Page Up"),
    PAGE_DOWN("pgdn", "\u001B[6~", null, "Page Down"),
    SHIFT_TAB("⇧tab", "\u001B[Z", null, "Shift+Tab"),
    SHIFT_LEFT("⇧←", "\u001B[1;2D", null, "Shift+←"),
}

/** Encodes ASCII control sequences for the sticky Ctrl modifier key. */
object TerminalControlSequence {
    fun encodeCtrl(ch: Char): String? = when (ch) {
        in 'a'..'z' -> (ch.code - 'a'.code + 1).toChar().toString()
        in 'A'..'Z' -> (ch.code - 'A'.code + 1).toChar().toString()
        '[' -> "\u001B"
        '\\' -> "\u001C"
        ']' -> "\u001D"
        '^' -> "\u001E"
        '_' -> "\u001F"
        '@' -> "\u0000"
        '?' -> "\u007F"
        else -> null
    }
}

enum class TerminalAnsiColor {
    STANDARD,
    MUTED,
    BLACK,
    RED,
    GREEN,
    YELLOW,
    BLUE,
    MAGENTA,
    CYAN,
    WHITE,
    BRIGHT_WHITE,
}

data class TerminalStyledSpan(
    val text: String,
    val color: TerminalAnsiColor = TerminalAnsiColor.STANDARD,
    val isBold: Boolean = false,
    val isDim: Boolean = false,
    val foregroundRgb: Int? = null,
    val backgroundRgb: Int? = null,
)

data class TerminalUiState(
    val commandInput: String = "",
    val draftsBySession: Map<String, String> = emptyMap(),
    val pendingKillSessionId: String? = null,
    val loadState: TerminalLoadState = TerminalLoadState.Idle,
    val isSendingInput: Boolean = false,
    val isReconnecting: Boolean = false,
    val ctrlModifierActive: Boolean = false,
    val metaModifierActive: Boolean = false,
    /** Keys go straight to the shell as they are typed. Off: a line is edited here and sent with Enter. */
    val liveInputEnabled: Boolean = false,
    val pendingRestartSessionId: String? = null,
    val restartingSessionId: String? = null,
    /** The last shell of this screen ended: the screen leaves once it is on top. */
    val exitNavigationPending: Boolean = false,
    /** The grid that fits this phone, and whether a resize to it is still on its way. */
    val localGrid: TerminalDimensions? = null,
    val resizePending: Boolean = false,
    val softWrapEnabled: Boolean = true,
    val browseMode: Boolean = false,
    val pendingScrollToBottomSessionId: String? = null,
    val failedQueuedInputsBySession: Map<String, Int> = emptyMap(),
    val failedQueueErrorBySession: Map<String, String> = emptyMap(),
    val bannerMessage: String? = null,
    val bannerIsError: Boolean = false,
    val access: TerminalAccess = TerminalAccess(),
    /** How many inputs wait for each terminal to reconnect. */
    val heldInputs: Map<String, Int> = emptyMap(),
    /** The last input did not fit in the reconnect buffer. */
    val heldInputFull: Boolean = false,
    /** Another shell may have come back, so what waited for the old one was not sent. */
    val heldInputDropped: Boolean = false,
) {
    val snapshot: TerminalSnapshot?
        get() = (loadState as? TerminalLoadState.Loaded)?.snapshot

    val sessions: List<TerminalSessionItem>
        get() = snapshot?.sessions ?: emptyList()

    val activeSession: TerminalSessionItem?
        get() {
            val snap = snapshot ?: return null
            val activeId = snap.activeSessionId
            return snap.sessions.firstOrNull { it.sessionId == activeId } ?: snap.sessions.firstOrNull()
        }

    val pendingModifier: TerminalModifier?
        get() = when {
            ctrlModifierActive -> TerminalModifier.CTRL
            metaModifierActive -> TerminalModifier.META
            else -> null
        }

    val activeHeldInputCount: Int
        get() = activeSession?.sessionId?.let { heldInputs[it] } ?: 0

    /** The active terminal is being reattached, or its keys wait for the connection to come back. */
    val isActiveReconnecting: Boolean
        get() = activeSession != null &&
            (isReconnecting || activeSession?.status == TerminalStatus.RECONNECTING || activeHeldInputCount > 0)

    /** Typing works: into the shell, or into the reconnect buffer while the terminal comes back. */
    val acceptsInput: Boolean
        get() = access.canOperate && restartingSessionId == null && !activeSessionEnded &&
            (activeSession?.status?.isInteractive == true || isActiveReconnecting)

    /** The shell is over: Reconnect cannot bring it back, Restart starts a new one. */
    val activeSessionEnded: Boolean
        get() = activeSession?.status == TerminalStatus.EXITED || activeSession?.status == TerminalStatus.CLOSED

    val showsFitPill: Boolean
        get() = shouldShowTerminalFitPill(activeSession, localGrid, resizePending)

    val activeFailedQueuedCount: Int
        get() = activeSession?.sessionId?.let { failedQueuedInputsBySession[it] } ?: 0

    val activeFailedQueueError: String?
        get() = activeSession?.sessionId?.let { failedQueueErrorBySession[it] }

    val showsDisconnectedBanner: Boolean
        get() = when (activeSession?.status) {
            TerminalStatus.RECONNECTING,
            TerminalStatus.ERROR,
            TerminalStatus.EXITED,
            TerminalStatus.CLOSED,
            -> true
            else -> false
        }
}

// State changes shared by the terminal view model, kept free of queues and coroutines.

internal fun TerminalUiState.withBanner(message: String?, isError: Boolean = false): TerminalUiState =
    copy(bannerMessage = message, bannerIsError = isError && message != null)

internal fun TerminalUiState.withoutModifiers(): TerminalUiState = copy(ctrlModifierActive = false, metaModifierActive = false)

/** The active session's draft text; "" once it was sent. */
internal fun TerminalUiState.withDraft(text: String): TerminalUiState {
    val id = activeSession?.sessionId
    return copy(commandInput = text, draftsBySession = if (id != null) draftsBySession + (id to text) else draftsBySession)
}

internal fun TerminalUiState.withFailedInputs(sessionId: String, count: Int, error: String): TerminalUiState = copy(
    failedQueuedInputsBySession = failedQueuedInputsBySession + (sessionId to count),
    failedQueueErrorBySession = failedQueueErrorBySession + (sessionId to error),
)

internal fun TerminalUiState.withoutFailedInputs(sessionId: String): TerminalUiState = copy(
    failedQueuedInputsBySession = failedQueuedInputsBySession - sessionId,
    failedQueueErrorBySession = failedQueueErrorBySession - sessionId,
)

/** Shows a listed session with the draft typed for it. */
internal fun TerminalUiState.withActiveSession(sessionId: String): TerminalUiState {
    val snap = snapshot ?: return this
    return copy(
        loadState = TerminalLoadState.Loaded(snap.copy(revision = snap.revision + 1L, activeSessionId = sessionId)),
        commandInput = draftsBySession[sessionId].orEmpty(),
    )
}

/** The host's answer to selecting a session. Some hosts answer without the list, which then stays as it was. */
internal fun TerminalUiState.snapshotSelecting(sessionId: String, answer: TerminalSnapshot): TerminalSnapshot =
    if (answer.sessions.isEmpty() && sessions.isNotEmpty()) {
        answer.copy(activeSessionId = answer.activeSessionId ?: sessionId, sessions = sessions)
    } else {
        answer.copy(activeSessionId = sessionId.takeIf { id -> answer.sessions.any { it.sessionId == id } } ?: answer.activeSessionId)
    }

internal fun TerminalUiState.isReattaching(sessionId: String): Boolean =
    sessions.any { it.sessionId == sessionId && it.status == TerminalStatus.RECONNECTING } ||
        (isReconnecting && activeSession?.sessionId == sessionId)

/** What stays on screen after a close: terminals of the same thread on the same computer, with a running one in front. */
internal fun TerminalSnapshot.remainingAfter(closed: TerminalSessionItem?): TerminalSnapshot {
    val thread = closed?.threadId?.let { HostScopedThreadId.parse(it).threadId }.orEmpty()
    val left = sessions.filter { item ->
        item.sessionId != closed?.sessionId &&
            (closed == null || item.environmentId.isBlank() || closed.environmentId.isBlank() || item.environmentId == closed.environmentId) &&
            (thread.isEmpty() || item.threadId.isBlank() || HostScopedThreadId.parse(item.threadId).threadId == thread)
    }
    val next = copy(sessions = left)
    return next.copy(activeSessionId = next.preferredLiveSessionId()?.takeIf { id -> left.any { it.sessionId == id } } ?: left.firstOrNull()?.sessionId)
}

/** Whether there is a terminal left worth staying for. */
internal val TerminalSnapshot.hasOpenTerminal: Boolean
    get() = sessions.any { it.status != TerminalStatus.EXITED && it.status != TerminalStatus.CLOSED }

internal fun TerminalUiState.withClosedSession(closedId: String, remaining: TerminalSnapshot): TerminalUiState =
    withoutFailedInputs(closedId).withBanner(TerminalStrings.closed).copy(
        loadState = TerminalLoadState.Loaded(remaining),
        commandInput = remaining.activeSessionId?.let { draftsBySession[it] }.orEmpty(),
        draftsBySession = draftsBySession - closedId,
    )

/** Puts a line that could not be sent back where it was typed. */
internal fun TerminalUiState.withRestoredDraft(sessionId: String, draft: String, error: String): TerminalUiState =
    withBanner(error, isError = true).copy(
        draftsBySession = draftsBySession + (sessionId to draft),
        commandInput = if (activeSession?.sessionId == sessionId) draft else commandInput,
    )

/** The bytes of a line edited on the phone, ending with Enter. With Ctrl, a single letter is that chord. */
internal fun terminalLinePayload(raw: String, ctrl: Boolean): String {
    val line = raw.trim()
    if (ctrl && line.length == 1) TerminalControlSequence.encodeCtrl(line[0])?.let { return it }
    return line.replace("\r\n", "\r").replace('\n', '\r') + "\r"
}

/** Updates a session that is already listed. */
internal fun TerminalUiState.withSession(item: TerminalSessionItem): TerminalUiState {
    val snap = snapshot?.takeIf { s -> s.sessions.any { it.sessionId == item.sessionId } } ?: return this
    return copy(
        loadState = TerminalLoadState.Loaded(
            snap.copy(
                revision = snap.revision + 1L,
                activeSessionId = snap.activeSessionId ?: item.sessionId,
                sessions = snap.sessions.map { if (it.sessionId == item.sessionId) item else it },
            ),
        ),
    )
}

/** Puts [item] in the place of [oldId], whose drafts and unsent input move along when the id changed. */
internal fun TerminalUiState.withReplacedSession(oldId: String, item: TerminalSessionItem): TerminalUiState {
    val snap = snapshot ?: return this
    val newId = item.sessionId
    fun <T> Map<String, T>.moved(): Map<String, T> = get(oldId)?.takeIf { newId != oldId }?.let { (this - oldId) + (newId to it) } ?: this
    val slot = listOf(oldId, newId).firstOrNull { id -> snap.sessions.any { it.sessionId == id } }
    val sessions = if (slot == null) snap.sessions + item else snap.sessions.map { if (it.sessionId == slot) item else it }
    val active = snap.activeSessionId?.takeIf { it != oldId } ?: newId
    return copy(
        loadState = TerminalLoadState.Loaded(snap.copy(revision = snap.revision + 1L, activeSessionId = active, sessions = sessions)),
        draftsBySession = draftsBySession.moved(),
        failedQueuedInputsBySession = failedQueuedInputsBySession.moved(),
        failedQueueErrorBySession = failedQueueErrorBySession.moved(),
    )
}

/** Nothing in flight belongs to the next client. */
internal fun TerminalUiState.detached(liveInput: Boolean): TerminalUiState = copy(
    isSendingInput = false,
    isReconnecting = false,
    restartingSessionId = null,
    exitNavigationPending = false,
    resizePending = false,
    liveInputEnabled = liveInput,
    access = TerminalAccess(),
    heldInputs = emptyMap(),
    heldInputFull = false,
    heldInputDropped = false,
    failedQueuedInputsBySession = emptyMap(),
    failedQueueErrorBySession = emptyMap(),
)

/** The host's active terminal, unless it ended while another one still runs. */
internal fun TerminalSnapshot.preferredLiveSessionId(): String? =
    sessions.firstOrNull { it.sessionId == activeSessionId && it.status != TerminalStatus.EXITED && it.status != TerminalStatus.CLOSED }?.sessionId
        ?: sessions.firstOrNull { it.status.isInteractive }?.sessionId
        ?: activeSessionId
