package si.goat.mobile.features.library.memory

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.BotNotesException

data class BotNotesFailure(val message: String, val retry: Boolean)

/** RN features/goat-bot/MobileBotMemory.tsx:80-99. */
internal class BotMemoryController(private val client: GoatMemoryClient?, private val environmentId: String, private val scope: CoroutineScope) {
    var notes by mutableStateOf<BotNotes?>(null)
        private set
    var failure by mutableStateOf<BotNotesFailure?>(null)
        private set
    private var job: Job? = null
    fun load() {
        val source = client ?: run { failure = BotNotesFailure("Couldn't load GOAT Bot's notes.", true); return }
        job?.cancel()
        job = scope.launch {
            try { notes = source.listBotNotes(environmentId); failure = null }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                failure = when {
                    e is BotNotesException && e.tag == "EnvironmentAuthorizationError" -> BotNotesFailure("This device can't read GOAT Bot's notes.", false)
                    e is BotNotesException && e.tag == "ChannelGatewayError" && e.reason == "not_home" -> BotNotesFailure("GOAT Bot's notes are on its home computer.", false)
                    else -> BotNotesFailure("Couldn't load GOAT Bot's notes.", true)
                }
            }
        }
    }
    fun cancel() { job?.cancel() }
}
