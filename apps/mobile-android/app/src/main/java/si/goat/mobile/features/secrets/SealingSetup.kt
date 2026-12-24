package si.goat.mobile.features.secrets

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.library.projects.ApprovalSigningException
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.PhoneApprovalContext
import si.goat.mobile.features.library.projects.QrApprovalTranscripts

/** Where the registration of this phone's key at a hub stands. */
enum class SealingSetupState {
    IDLE,
    WORKING,

    /** Someone has to approve it on the hub's own screen. */
    WAITS_FOR_APPROVAL,

    /** The hub has this key already, so the target is the one that is too old. */
    ALREADY_DONE,

    /** Only a new pairing with the hub can replace the key it has. */
    PAIR_AGAIN,
    NO_BIOMETRICS,
    FAILED,
}

sealed interface KeyBindAnswer {
    data object Waits : KeyBindAnswer
    data object SameKey : KeyBindAnswer
    data class Refused(val code: String?, val pairingGen: Long?) : KeyBindAnswer
    data object Unreachable : KeyBindAnswer
}

/** The calls to the hub that registers the key. */
interface SealingSetupCalls {
    /** Null when the hub does not say which account and mesh it belongs to. */
    suspend fun phoneContext(hubEnvironmentId: String): PhoneApprovalContext?
    suspend fun bind(hubEnvironmentId: String, request: BindApprovalKeyRequest): KeyBindAnswer
}

/** Registers this phone's key at the hub, so that computers behind it can offer to seal. Main thread only. */
@Stable
internal class SealingSetup(private val calls: SealingSetupCalls, private val signer: ApprovalSigner) {
    var state by mutableStateOf(SealingSetupState.IDLE)
        private set

    suspend fun start(hubEnvironmentId: String, reason: String) {
        if (state == SealingSetupState.WORKING) return
        state = SealingSetupState.WORKING
        try {
            state = register(hubEnvironmentId, reason)
        } finally {
            if (state == SealingSetupState.WORKING) state = SealingSetupState.IDLE
        }
    }

    /** The key of this phone is gone, and the hub still has the old one. */
    fun pairAgain() { state = SealingSetupState.PAIR_AGAIN }

    private suspend fun register(hub: String, reason: String): SealingSetupState {
        val context = calls.phoneContext(hub) ?: return SealingSetupState.PAIR_AGAIN
        val signPub = when (val key = approvalKey(signer, reason)) {
            is ApprovalKey.Ready -> key.signPub
            ApprovalKey.NoBiometrics -> return SealingSetupState.NO_BIOMETRICS
            ApprovalKey.NotMade -> return SealingSetupState.IDLE
        }
        var pairingGen = 0L
        repeat(2) {
            val transcript = runCatching {
                QrApprovalTranscripts.buildPhoneBindSessionV1Transcript(
                    context.meshId, context.phoneId, pairingGen, ApprovalCodec.decode(context.noisePub), ApprovalCodec.decode(signPub),
                )
            }.getOrNull() ?: return SealingSetupState.FAILED
            val proof = signer.sign(ApprovalCodec.encode(transcript), reason).getOrElse { return afterSigningError(it) }
            when (val answer = calls.bind(hub, BindApprovalKeyRequest(context.meshId, pairingGen, signPub, proof))) {
                KeyBindAnswer.Waits -> return SealingSetupState.WAITS_FOR_APPROVAL
                KeyBindAnswer.SameKey -> return SealingSetupState.ALREADY_DONE
                KeyBindAnswer.Unreachable -> return SealingSetupState.FAILED
                is KeyBindAnswer.Refused -> when {
                    answer.code == "already_bound" -> return SealingSetupState.PAIR_AGAIN
                    answer.code == "pairing_gen_mismatch" && answer.pairingGen != null -> pairingGen = answer.pairingGen
                    else -> return SealingSetupState.FAILED
                }
            }
        }
        return SealingSetupState.FAILED
    }

    private fun afterSigningError(error: Throwable): SealingSetupState {
        if (error is CancellationException) throw error
        return if ((error as? ApprovalSigningException)?.code == "ERR_BIOMETRIC_CANCELLED") SealingSetupState.IDLE else SealingSetupState.FAILED
    }
}

internal sealed interface ApprovalKey {
    class Ready(val signPub: String) : ApprovalKey
    data object NoBiometrics : ApprovalKey

    /** The person closed the prompt. */
    data object NotMade : ApprovalKey
}

/** This phone's approval key. A new one is made only when there is none, because making one deletes the old one. */
internal suspend fun approvalKey(signer: ApprovalSigner, reason: String): ApprovalKey {
    val status = signer.status()
    if (!status.biometricAvailable) return ApprovalKey.NoBiometrics
    if (status.provisioned && !status.signPub.isNullOrBlank()) return ApprovalKey.Ready(status.signPub)
    val made = signer.provision(reason).getOrElse {
        if (it is CancellationException) throw it
        return ApprovalKey.NotMade
    }
    return made.signPub?.takeIf { made.provisioned && it.isNotBlank() }?.let { ApprovalKey.Ready(it) } ?: ApprovalKey.NotMade
}

/** The step on the card. It disappears once the hub says that nothing is missing there. */
@Composable
internal fun SealingSetupStep(state: SealingSetupState, hubName: String?, enabled: Boolean, onStart: () -> Unit) {
    if (state == SealingSetupState.ALREADY_DONE) return
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val message = when (state) {
        SealingSetupState.WAITS_FOR_APPROVAL -> text.setupWaits(hubName)
        SealingSetupState.PAIR_AGAIN -> text.setupPairAgain(hubName)
        SealingSetupState.NO_BIOMETRICS -> text.setupNoBiometrics
        SealingSetupState.FAILED -> text.setupFailed
        SealingSetupState.IDLE, SealingSetupState.WORKING, SealingSetupState.ALREADY_DONE -> null
    }
    val canStart = state == SealingSetupState.IDLE || state == SealingSetupState.WORKING || state == SealingSetupState.FAILED
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (message != null) {
            Text(
                message,
                style = GoatTheme.type.caption,
                color = if (state == SealingSetupState.FAILED) colors.danger else colors.foregroundMuted,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        if (canStart) {
            GoatSecondaryButton(
                text = if (state == SealingSetupState.WORKING) text.setupWorking else text.setupStart,
                onClick = onStart,
                enabled = enabled && state != SealingSetupState.WORKING,
            )
        }
    }
}
