package si.goat.mobile.features.secrets

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.ffi.CheckOpening
import si.goat.mobile.core.ffi.MachineKeys
import si.goat.mobile.core.ffi.PhoneCheckRun
import si.goat.mobile.core.ffi.PinProvenance
import si.goat.mobile.core.ffi.SecretSealBridge
import si.goat.mobile.core.ffi.SecretSealException
import si.goat.mobile.core.transport.MachinePin
import si.goat.mobile.core.transport.MachinePinStore

/** The time a check may take, the same as in Rust and on the host. */
internal const val MACHINE_CHECK_TTL_MS = 120_000L

/** Why a check of a computer with six digits stopped. */
enum class MachineCheckProblem(val canRetry: Boolean = true) {
    WINDOW_CLOSED,
    BUSY,
    TOO_MANY(canRetry = false),
    NOT_AVAILABLE(canRetry = false),
    EXPIRED,
    OTHER_MACHINE(canRetry = false),
    DIFFERENT(canRetry = false),
    OFFLINE,
    SAVE_FAILED,
    FAILED,
}

sealed interface MachineCheckState {
    data object Starting : MachineCheckState
    data class Compare(val digits: String, val endsAtMs: Long) : MachineCheckState
    data class Stopped(val problem: MachineCheckProblem) : MachineCheckState
    data object Confirmed : MachineCheckState
}

/** The keys that an open connection to a computer was made with. */
data class SessionKeys(val machineNoisePubB64: String, val phoneNoisePubB64: String)

sealed interface MachineCheckAnswer {
    data class Reply(val json: JSONObject) : MachineCheckAnswer
    data class Refused(val code: String?) : MachineCheckAnswer
    data object Unreachable : MachineCheckAnswer
}

/** Always this phone's own connection to the computer, never a hub. */
interface MachineCheckCalls {
    /** Opens the connection when there is none. Null when the computer cannot be reached. */
    suspend fun connect(environmentId: String): SessionKeys?
    suspend fun send(environmentId: String, request: JSONObject): MachineCheckAnswer
}

/** What the card may offer about the target of a way. */
interface MachineChecks {
    /** This phone paired with the target, and the target said that it takes part. */
    fun isOffered(path: SecretAnswerPath): Boolean

    /** A person confirmed the keys of the computer at the other end of a direct connection. */
    fun isConfirmed(path: SecretAnswerPath): Boolean
    fun session(path: SecretAnswerPath): MachineCheckSession?
}

/** One sheet's checks of [saved]. Only a tap on "the numbers match" confirms the computer. Main thread only. */
@Stable
class MachineCheckSession(
    val machineName: String,
    private val saved: MachineKeys,
    private val calls: MachineCheckCalls,
    private val seal: SecretSealBridge,
    private val pins: MachinePinStore,
    private val nowMs: () -> Long = System::currentTimeMillis,
) {
    var state by mutableStateOf<MachineCheckState>(MachineCheckState.Starting)
        private set

    private var runId: String? = null
    private var run: PhoneCheckRun? = null
    private var hostNonce: String? = null

    suspend fun start() {
        end()
        state = MachineCheckState.Starting
        state = try {
            compare()
        } catch (error: SecretSealException) {
            MachineCheckState.Stopped(problemOf(error))
        }
        if (state is MachineCheckState.Stopped) end()
    }

    private suspend fun compare(): MachineCheckState {
        val session = calls.connect(saved.environmentId) ?: return stopped(MachineCheckProblem.OFFLINE)
        val opened = when (val answer = calls.send(saved.environmentId, JSONObject().put("op", "start"))) {
            is MachineCheckAnswer.Reply -> answer.json.takeIf { it.opt("step") == "opened" } ?: return stopped(MachineCheckProblem.FAILED)
            is MachineCheckAnswer.Refused -> return stopped(startProblem(answer.code))
            MachineCheckAnswer.Unreachable -> return stopped(MachineCheckProblem.OFFLINE)
        }
        val opening = CheckOpening(opened.optString("runId"), opened.optString("hostSignPub"), opened.optString("hostNoisePub"), opened.optString("commit"))
        runId = opening.runId
        val startedAt = nowMs()
        val phone = seal.startCheck(opening, saved, session.machineNoisePubB64, session.phoneNoisePubB64, startedAt)
        run = phone
        val reveal = JSONObject().put("op", "reveal").put("runId", opening.runId).put("nonce", phone.phoneNonceB64())
        val nonce = when (val answer = calls.send(saved.environmentId, reveal)) {
            is MachineCheckAnswer.Reply -> answer.json.takeIf { it.opt("step") == "revealed" }?.optString("nonce") ?: return stopped(MachineCheckProblem.FAILED)
            is MachineCheckAnswer.Refused -> return stopped(if (answer.code in overCodes) MachineCheckProblem.EXPIRED else MachineCheckProblem.FAILED)
            MachineCheckAnswer.Unreachable -> return stopped(MachineCheckProblem.OFFLINE)
        }
        hostNonce = nonce
        return MachineCheckState.Compare(phone.code(nonce, nowMs()), startedAt + MACHINE_CHECK_TTL_MS)
    }

    /** The person said that both screens show the same digits. */
    suspend fun confirm() {
        val phone = run
        val nonce = hostNonce
        if (state !is MachineCheckState.Compare || phone == null || nonce == null) return
        state = try {
            val pin = MachinePin(phone.confirmed(nonce, nowMs()), PinProvenance.SAS_VERIFIED, machineName, nowMs())
            if (pins.save(pin)) MachineCheckState.Confirmed else stopped(MachineCheckProblem.SAVE_FAILED)
        } catch (error: SecretSealException) {
            stopped(problemOf(error))
        }
        end()
    }

    suspend fun differ() {
        if (state !is MachineCheckState.Compare) return
        state = stopped(MachineCheckProblem.DIFFERENT)
        end()
    }

    suspend fun expire() {
        if (state !is MachineCheckState.Compare) return
        state = stopped(MachineCheckProblem.EXPIRED)
        end()
    }

    /** Takes the digits off the computer's screen. It also runs while the sheet goes away. */
    suspend fun end() {
        val id = runId ?: return
        runId = null
        hostNonce = null
        run?.close()
        run = null
        withContext(NonCancellable) { calls.send(saved.environmentId, JSONObject().put("op", "end").put("runId", id)) }
    }

    private fun stopped(problem: MachineCheckProblem) = MachineCheckState.Stopped(problem)

    private fun problemOf(error: SecretSealException) = when (error.code) {
        SecretSealException.OTHER_MACHINE -> MachineCheckProblem.OTHER_MACHINE
        SecretSealException.EXPIRED -> MachineCheckProblem.EXPIRED
        SecretSealException.UNAVAILABLE -> MachineCheckProblem.NOT_AVAILABLE
        else -> MachineCheckProblem.FAILED
    }

    /** The app gets a refusal's code and not its reason. For the first step each reason has a code of its own. */
    private fun startProblem(code: String?) = when (code) {
        "failed_precondition", "window_not_open" -> MachineCheckProblem.WINDOW_CLOSED
        "conflict", "machine_check_busy" -> MachineCheckProblem.BUSY
        "resource_exhausted", "machine_check_limit" -> MachineCheckProblem.TOO_MANY
        "unavailable", "not_available", "permission_denied", "not_allowed" -> MachineCheckProblem.NOT_AVAILABLE
        else -> MachineCheckProblem.FAILED
    }

    private companion object {
        val overCodes = setOf("failed_precondition", "machine_check_over")
    }
}
