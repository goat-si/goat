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
    class Delta internal constructor(val data: String, val startsOver: Boolean, val next: Position)

    private val lock = Any()
    private val text = StringBuilder()
    private var textStart = 0L

    /** The text before [textStart] left the terminal on its alternate screen. */
    private var startsFullScreen = false
    private var generation = 0L
    private val _revision = MutableStateFlow(0L)

    /** Changes with every write. */
    val revision: StateFlow<Long> = _revision.asStateFlow()

    fun write(data: String, startsOver: Boolean = false) {
        if (data.isEmpty() && !startsOver) return
        synchronized(lock) {
            if (startsOver) {
                text.setLength(0)
                textStart = 0L
                startsFullScreen = false
                generation += 1L
            }
            text.append(data)
            // Trimmed a quarter at a time, so a chatty terminal does not move the whole history on every frame.
            if (text.length > limitChars + limitChars / 4) {
                val cut = cutPoint(text.length - limitChars)
                startsFullScreen = endsFullScreen(cut)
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
            Delta(text.substring((position.offset - textStart).toInt()), startsOver = false, next)
        }
    }

    /** True while a full-screen program has the terminal: its screen is not a log of lines. */
    val showsFullScreenProgram: Boolean
        get() = synchronized(lock) { endsFullScreen(text.length) }

    /** Whether the terminal is on its alternate screen after the first [length] characters of [text]. */
    private fun endsFullScreen(length: Int): Boolean {
        fun last(suffix: Char) = ALTERNATE_SCREEN_MODES.maxOf { mode ->
            val sequence = "\u001B[?$mode$suffix"
            if (length < sequence.length) -1 else text.lastIndexOf(sequence, length - sequence.length)
        }
        val entered = last('h')
        val left = last('l')
        return if (entered == left) startsFullScreen else entered > left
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
