package si.goat.mobile.features.bots.face

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.core.ffi.DirectBotFaceUniFfi

/** Which face to show: the shared Rust function, with its hold, its finished window and its two hours until sleep. */
internal interface BotFaceRules {
    /** Null when the library is not there. */
    fun advance(previous: BotFaceTrack?, input: BotFaceInput, isReading: Boolean, nowMs: Long): BotFaceTrack?

    /** When a message that was not answered stops counting as being read. */
    fun readingUntil(messageAtMs: Long): Long?

    object Shared : BotFaceRules {
        override fun advance(previous: BotFaceTrack?, input: BotFaceInput, isReading: Boolean, nowMs: Long) =
            DirectBotFaceUniFfi.advanceStateOrNull(previous, input, isReading, nowMs)

        override fun readingUntil(messageAtMs: Long) = DirectBotFaceUniFfi.readingUntilOrNull(messageAtMs)
    }
}

/** The state of one face over time. */
internal class BotFaceStates(private val rules: BotFaceRules = BotFaceRules.Shared) {
    private var track: BotFaceTrack? = null

    var state by mutableStateOf(BotFaceState.IDLE)
        private set

    /** Reads [input] at [nowMs]. Returns when the state may change with no new input, or null. */
    fun read(input: BotFaceInput, nowMs: Long): Long? {
        val readingUntil = input.unansweredSinceMs?.let(rules::readingUntil)?.takeIf { it > nowMs }
        val next = rules.advance(track, input, readingUntil != null, nowMs)
        track = next
        state = next?.shown ?: plainState(input)
        return listOfNotNull(next?.wakeAtMs, readingUntil).minOrNull()
    }

    /** What the app knows without the library. */
    private fun plainState(input: BotFaceInput) = when {
        input.waitingCount > 0 || input.shell?.asksPerson == true -> BotFaceState.WAITING
        input.shell?.runStatus != null || (input.tasks?.active ?: 0) > 0 -> BotFaceState.WORKING
        else -> BotFaceState.IDLE
    }
}

/** The state to draw now. It asks again when [input] changes and when a hold or a window ends, while the screen is used. */
@Composable
internal fun rememberBotFaceState(
    input: BotFaceInput,
    rules: BotFaceRules = BotFaceRules.Shared,
    now: () -> Long = System::currentTimeMillis,
): BotFaceState {
    val states = remember(rules) { BotFaceStates(rules).also { it.read(input, now()) } }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(states, input, owner) {
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                val wakeAt = states.read(input, now()) ?: break
                delay((wakeAt - now()).coerceAtLeast(1))
            }
        }
    }
    return states.state
}
