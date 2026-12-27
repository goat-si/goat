package si.goat.mobile.features.liveview.remotebrowser

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText

/** Feed projection supplied by the host, including computer-use history as well as current runs. */
data class AutomationActivity(
    val status: String,
    val computerUse: Boolean,
    val target: String? = null,
    val sourceThreadId: String? = null,
    val threadId: String? = null,
)
data class AutomationFeedEntry(val activities: List<AutomationActivity>)
data class ActiveThreadAutomation(val active: Boolean, val target: String?, val threadId: String?)
data class RemoteMachineTarget(val nodeId: String, val name: String)

fun findActiveThreadAutomation(feed: List<AutomationFeedEntry>): ActiveThreadAutomation {
    for (entry in feed.asReversed()) for (activity in entry.activities.asReversed()) {
        if (activity.computerUse && (activity.status == "running" || activity.status == "waiting")) {
            return ActiveThreadAutomation(true, activity.target, activity.sourceThreadId ?: activity.threadId)
        }
    }
    return ActiveThreadAutomation(false, null, null)
}

fun automationTitle(target: String?): Wave11FText = when {
    target.isNullOrEmpty() -> Wave11FText.Res(R.string.w11f_remote_computer_use_active)
    target == "browser" -> Wave11FText.Res(R.string.b26_live_controls_browser)
    target == "phone" -> Wave11FText.Res(R.string.b26_live_controls_phone)
    target == "desktop" -> Wave11FText.Res(R.string.b26_live_controls_desktop)
    else -> Wave11FText.Res(R.string.w11f_remote_controlling_target, target)
}
fun automationStopLabel(stopping: Boolean): Wave11FText = Wave11FText.Res(
    if (stopping) R.string.w11f_remote_stopping_ellipsis else R.string.w11f_remote_emergency_stop,
)
val AUTOMATION_STOPPED: Wave11FText = Wave11FText.Res(R.string.w11f_remote_computer_use_stopped)
val AUTOMATION_RESUME: Wave11FText = Wave11FText.Res(R.string.w11f_remote_resume_on_desktop)
private const val STOP_REASON = "Emergency stop requested from mobile"

fun automationRemoteMachine(machine: RemoteMachineTarget?, threadId: String?): RemoteMachineTarget? {
    if (machine != null) return machine
    val rest = threadId?.removePrefix("goat2-remote:") ?: return null
    if (!threadId.startsWith("goat2-remote:")) return null
    val separator = rest.indexOf(':')
    if (separator <= 0 || separator == rest.lastIndex) return null
    val encoded = rest.substring(0, separator)
    val node = try {
        val bytes = ByteArrayOutputStream()
        var i = 0
        while (i < encoded.length) {
            if (encoded[i] == '%') {
                if (i + 2 >= encoded.length) return null
                bytes.write(encoded.substring(i + 1, i + 3).toInt(16))
                i += 3
            } else {
                val codePoint = encoded.codePointAt(i)
                bytes.write(String(Character.toChars(codePoint)).toByteArray(Charsets.UTF_8))
                i += Character.charCount(codePoint)
            }
        }
        Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes.toByteArray())).toString()
    } catch (_: IllegalArgumentException) { return null
    } catch (_: java.nio.charset.CharacterCodingException) { return null }
    return node.takeIf { it.isNotEmpty() }?.let { RemoteMachineTarget(it, it) }
}

/** Implementations send goat2.stopComputerUse with reason and, for remote targets, machine and threadId. */
fun interface ComputerUseStopClient {
    suspend fun stop(environmentId: String, machine: RemoteMachineTarget?, threadId: String?, reason: String)
}
enum class AutomationStopStatus { IDLE, STOPPING, STOPPED, ERROR }
data class AutomationScope(val environmentId: String, val threadId: String?, val nodeId: String?)
data class AutomationStopState(
    val status: AutomationStopStatus = AutomationStopStatus.IDLE,
    val error: Wave11FText? = null,
    val scope: AutomationScope? = null,
    val stoppedScope: AutomationScope? = null,
)

class AutomationStripViewModel(private val client: ComputerUseStopClient) : ViewModel() {
    private val mutableState = MutableStateFlow(AutomationStopState())
    val state = mutableState.asStateFlow()
    private var inFlight = false

    suspend fun stop(environmentId: String, machine: RemoteMachineTarget?, threadId: String?) {
        if (inFlight) return
        inFlight = true
        val scope = AutomationScope(environmentId, threadId, machine?.nodeId)
        mutableState.value = AutomationStopState(AutomationStopStatus.STOPPING, scope = scope, stoppedScope = mutableState.value.stoppedScope)
        try {
            client.stop(environmentId, machine, if (machine != null) threadId else null, STOP_REASON)
            mutableState.value = AutomationStopState(AutomationStopStatus.STOPPED, scope = scope, stoppedScope = scope)
        } catch (cancelled: CancellationException) {
            mutableState.value = AutomationStopState(stoppedScope = mutableState.value.stoppedScope)
            throw cancelled
        } catch (error: Exception) {
            val hostMessage = error.message?.trim()?.takeIf { it.isNotEmpty() }
            val errorText = if (hostMessage != null) {
                Wave11FText.Raw(hostMessage)
            } else {
                Wave11FText.Res(R.string.w11f_remote_could_not_stop_computer_use)
            }
            mutableState.value = AutomationStopState(AutomationStopStatus.ERROR, errorText, scope, mutableState.value.stoppedScope)
        } finally {
            inFlight = false
        }
    }

    fun requestStop(environmentId: String, machine: RemoteMachineTarget?, threadId: String?) {
        viewModelScope.launch { stop(environmentId, machine, threadId) }
    }
}
