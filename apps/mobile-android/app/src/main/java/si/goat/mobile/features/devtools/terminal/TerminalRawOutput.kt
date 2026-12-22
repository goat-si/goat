package si.goat.mobile.features.devtools.terminal

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.unwrapLiveCoreClient

/**
 * What one terminal printed, as the host sent it, so a terminal emulator can draw it. A reader keeps its own
 * [Position] and asks for what came after it; a reader that fell behind, or saw another shell, starts over.
 */
class TerminalRawOutput(private val limitChars: Int = DEFAULT_LIMIT_CHARS) {
    class Position internal constructor(internal val generation: Long, internal val offset: Long)

    /** [data] follows what the reader has, or replaces all of it when [startsOver]. */
    class Delta internal constructor(
        val data: String,
        val startsOver: Boolean,
        val next: Position,
        /** How much of [data] the host repeated from before. Questions in it were answered long ago. */
        val replayedLength: Int = 0,
    )

    /** Which shell the terminal runs, counted from the first one seen, and whether this phone follows it right now. */
    data class Attachment(val count: Long = 0L, val shell: Long = 0L, val current: Boolean = true)

    private val lock = Any()
    private val text = StringBuilder()
    private var textStart = 0L

    /** The text before [textStart] left the terminal on its alternate screen. */
    private var startsFullScreen = false
    private var startsWithCursorKeys = false
    private var replayedUntil = 0L
    private var epoch: Long? = null
    private var generation = 0L
    private val _revision = MutableStateFlow(0L)
    private val _attachment = MutableStateFlow(Attachment())

    /** Changes with every write. */
    val revision: StateFlow<Long> = _revision.asStateFlow()
    val attachment: StateFlow<Attachment> = _attachment.asStateFlow()

    /**
     * The host lost its own connection to the shell, which runs on, and attaches to it again under a new epoch. No longer
     * known once this phone was away too: the shell may have been replaced meanwhile.
     */
    @Volatile
    var hostLostShell: Boolean = false

    /** The host has caught this phone up. Another [epoch] counts as another shell, unless [hostLostShell] explains it. */
    fun attached(epoch: Long, phoneReturned: Boolean = false) = synchronized(lock) {
        val explained = hostLostShell && !phoneReturned
        val replaced = !explained && this.epoch.let { it != null && it != epoch }
        hostLostShell = false
        this.epoch = epoch
        _attachment.update { Attachment(it.count + 1L, if (replaced) it.shell + 1L else it.shell, current = true) }
    }

    /** The connection to the shell is gone. Ignored when it is already back since [seen]. */
    fun detached(seen: Attachment = attachment.value) =
        _attachment.update { if (it.count == seen.count) it.copy(current = false) else it }

    /** This phone has no connection to the machine. */
    fun connectionLost(seen: Attachment = attachment.value) {
        hostLostShell = false
        detached(seen)
    }

    /** Clearing a terminal gives the same shell a new epoch. */
    fun followEpoch(epoch: Long) = synchronized(lock) { this.epoch = epoch }

    fun write(data: String, startsOver: Boolean = false, isReplay: Boolean = false) {
        if (data.isEmpty() && !startsOver) return
        synchronized(lock) {
            if (startsOver) {
                text.setLength(0)
                if (data.isEmpty()) text.trimToSize()
                textStart = 0L
                replayedUntil = 0L
                startsFullScreen = false
                startsWithCursorKeys = false
                generation += 1L
            }
            text.append(data)
            if (isReplay) replayedUntil = textStart + text.length
            // Trimmed a quarter at a time, so a chatty terminal does not move the whole history on every frame.
            if (text.length > limitChars + limitChars / 4) {
                val cut = cutPoint(text.length - limitChars)
                startsFullScreen = endsWith(ALTERNATE_SCREEN_MODES, cut, startsFullScreen)
                startsWithCursorKeys = endsWith(CURSOR_KEY_MODES, cut, startsWithCursorKeys)
                text.delete(0, cut)
                textStart += cut
            }
        }
        _revision.update { it + 1L }
    }

    fun clear() = write("", startsOver = true)

    fun readFrom(position: Position?): Delta = synchronized(lock) {
        val end = textStart + text.length
        val next = Position(generation, end)
        if (position == null || position.generation != generation || position.offset < textStart) {
            Delta(if (startsFullScreen) ENTER_ALTERNATE_SCREEN + text else text.toString(), startsOver = true, next)
        } else {
            val data = text.substring((position.offset - textStart).toInt())
            Delta(data, startsOver = false, next, (replayedUntil - position.offset).coerceIn(0L, data.length.toLong()).toInt())
        }
    }

    /** True while a full-screen program has the terminal: its screen is not a log of lines. */
    val showsFullScreenProgram: Boolean
        get() = synchronized(lock) { endsWith(ALTERNATE_SCREEN_MODES, text.length, startsFullScreen) }

    /** Arrow, Home and End keys as the running program asked for them (DECCKM, which full-screen programs turn on). */
    fun encodeKey(input: String): String {
        // Text the keyboard was still composing can come in front of the key.
        if (input.length < 3 || !input.startsWith("\u001B[", input.length - 3) || input.last() !in "ABCDHF") return input
        val applicationKeys = synchronized(lock) { endsWith(CURSOR_KEY_MODES, text.length, startsWithCursorKeys) }
        return if (applicationKeys) input.dropLast(2) + "O" + input.last() else input
    }

    /** Whether one of [modes] is on after the first [length] characters of [text]; [before] it, at the start. */
    private fun endsWith(modes: List<String>, length: Int, before: Boolean): Boolean {
        fun last(suffix: Char) = modes.maxOf { mode ->
            val sequence = "\u001B[?$mode$suffix"
            if (length < sequence.length) -1 else text.lastIndexOf(sequence, length - sequence.length)
        }
        val on = last('h')
        val off = last('l')
        return if (on == off) before else on > off
    }

    /** The kept text starts after a line break where there is one close by, else never inside a surrogate pair. */
    private fun cutPoint(minimum: Int): Int {
        val lineBreak = text.indexOf("\n", minimum)
        if (lineBreak in minimum until minimum + MAX_CUT_SEARCH) return lineBreak + 1
        return if (text[minimum].isLowSurrogate()) minimum + 1 else minimum
    }

    companion object {
        const val DEFAULT_LIMIT_CHARS: Int = 512 * 1024
        private const val MAX_CUT_SEARCH = 4096
        private const val ENTER_ALTERNATE_SCREEN = "\u001B[?1049h"
        private val ALTERNATE_SCREEN_MODES = listOf("1049", "1047", "47")
        private val CURSOR_KEY_MODES = listOf("1")
    }
}

/** What this phone may do with a machine's terminals (the terminal:read and terminal:operate scopes of its pairing). */
data class TerminalAccess(val canRead: Boolean = true, val canOperate: Boolean = true) {
    companion object {
        private const val READ = "terminal:read"
        private const val OPERATE = "terminal:operate"

        /** A hello without scopes comes from an older pairing, which may do everything. */
        internal fun fromHello(hello: JSONObject): TerminalAccess {
            val listed = hello.optJSONArray("scopes") ?: return TerminalAccess()
            val scopes = List(listed.length()) { listed.optString(it) }
            return TerminalAccess(canRead = READ in scopes || OPERATE in scopes, canOperate = OPERATE in scopes)
        }
    }
}

/** Implemented by clients that stream terminal output themselves; [LiveGoatCoreClient] is reached through its frames. */
interface TerminalEmulationClient {
    fun terminalRawOutput(sessionId: String): TerminalRawOutput
    fun terminalAccess(environmentId: String?): Flow<TerminalAccess>
}

/** The output an emulator draws for this terminal, or null for clients that only have finished lines (demo, preview). */
internal fun GoatCoreClient.terminalRawOutput(sessionId: String): TerminalRawOutput? =
    (this as? TerminalEmulationClient)?.terminalRawOutput(sessionId)
        ?: unwrapLiveCoreClient()?.runtime?.frames?.terminalState?.rawOutput(sessionId)

/** Follows the pairing of the machine that carries [environmentId]. Everything is allowed until it says otherwise. */
internal fun GoatCoreClient.terminalAccess(environmentId: String?): Flow<TerminalAccess> {
    (this as? TerminalEmulationClient)?.let { return it.terminalAccess(environmentId) }
    val runtime = unwrapLiveCoreClient()?.runtime ?: return flowOf(TerminalAccess())
    return runtime.frames.terminalState.accessByHost.map { byHost ->
        val transport = runtime.resolveTransportAndMachine(environmentId).first ?: environmentId.orEmpty()
        runtime.frames.localNodeIdsFor(transport).firstNotNullOfOrNull(byHost::get) ?: TerminalAccess()
    }.distinctUntilChanged()
}
