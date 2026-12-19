package si.goat.mobile.features.voiceinput

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.R
import si.goat.mobile.features.wave11f.Wave11FText
import si.goat.mobile.features.wave11f.resolve

/**
 * Snapshot of the process-wide dictation owner driving [GlobalVoiceInputControl] and
 * [EdgeDictationPill], aligned with RN VoiceInputProvider.tsx:156-169 and
 * GlobalVoiceInputControl.tsx:50-57.
 */
data class GlobalVoiceInputSnapshot(
    val state: VoiceInputState = VoiceInputState(),
    val ownerKey: String? = null,
    val label: String? = null,
    val isAvailable: Boolean = false,
    val focusedOwners: Set<String> = emptySet(),
    val activeOwnerId: Int? = null,
) {
    val presentation: VoicePresentation
        get() = voicePresentation(state, isAvailable = isAvailable)

    /**
     * RN GlobalVoiceInputControl.tsx:53-56:
     * visible = presentation.statusLabel !== null &&
     *           !(voice.ownerKey && voice.focusedOwners.has(voice.ownerKey))
     */
    val isEdgePillVisible: Boolean
        get() = presentation.status != null &&
            !(ownerKey != null && ownerKey in focusedOwners)
}

sealed interface EdgeDictationTrailingAction {
    data object Finish : EdgeDictationTrailingAction
    data object Retry : EdgeDictationTrailingAction
    data object OpenSettings : EdgeDictationTrailingAction
    data object Busy : EdgeDictationTrailingAction
    data object None : EdgeDictationTrailingAction
}

data class EdgeDictationPillPresentation(
    val visible: Boolean,
    val isError: Boolean,
    val label: Wave11FText,
    val destination: Wave11FText?,
    val status: Wave11FText?,
    @StringRes val collapsedAccessibilityLabelRes: Int,
    val collapsedAccessibilityHint: Wave11FText,
    @StringRes val expandedLabelAccessibilityLabelRes: Int?,
    val expandedLabelAccessibilityHint: Wave11FText,
    val cancelAccessibilityLabel: Wave11FText,
    val trailingAction: EdgeDictationTrailingAction,
)

@Composable
fun EdgeDictationPillPresentation.resolveStatus(): String? {
    val base = status?.resolve() ?: return null
    val dest = destination?.resolve() ?: return base
    return "$base \u00B7 $dest"
}

fun EdgeDictationPillPresentation.resolveStatus(resources: Resources): String? {
    val base = status?.resolve(resources) ?: return null
    val dest = destination?.resolve(resources) ?: return base
    return "$base \u00B7 $dest"
}

@Composable
fun EdgeDictationPillPresentation.resolveCollapsedAccessibilityLabel(): String {
    return stringResource(
        collapsedAccessibilityLabelRes,
        resolveStatus().orEmpty(),
        label.resolve(),
    )
}

@Composable
fun EdgeDictationPillPresentation.resolveExpandedLabelAccessibilityLabel(): String {
    val resolvedLabel = label.resolve()
    if (isError) return resolveStatus() ?: resolvedLabel
    val resolvedDestination = destination?.resolve()
    val resId = expandedLabelAccessibilityLabelRes
    return if (resId != null && resolvedDestination != null) {
        stringResource(resId, resolvedLabel, resolvedDestination)
    } else {
        resolvedLabel
    }
}

/**
 * Pure presentation mapping for [EdgeDictationPill], matching RN EdgeDictationPill.tsx:74-224.
 */
fun edgeDictationPillPresentation(snapshot: GlobalVoiceInputSnapshot): EdgeDictationPillPresentation {
    val presentation = snapshot.presentation
    val phase = snapshot.state.phase
    val isError = phase == VoicePhase.ERROR
    val openSettings = isError && snapshot.state.errorAction == VoiceErrorAction.SETTINGS
    val label: Wave11FText = snapshot.label?.takeIf { it.isNotBlank() }?.let { Wave11FText.Raw(it) }
        ?: Wave11FText.Res(R.string.w11f_voice_draft)
    val destination = if (isError) null else presentation.destination
    val status = presentation.status
    val trailingAction = when (phase) {
        VoicePhase.RECORDING -> EdgeDictationTrailingAction.Finish
        VoicePhase.ERROR -> when {
            !snapshot.isAvailable -> EdgeDictationTrailingAction.None
            openSettings -> EdgeDictationTrailingAction.OpenSettings
            else -> EdgeDictationTrailingAction.Retry
        }
        VoicePhase.PREPARING, VoicePhase.TRANSCRIBING -> EdgeDictationTrailingAction.Busy
        VoicePhase.IDLE -> EdgeDictationTrailingAction.None
    }
    return EdgeDictationPillPresentation(
        visible = snapshot.isEdgePillVisible,
        isError = isError,
        label = label,
        destination = destination,
        status = status,
        collapsedAccessibilityLabelRes = R.string.w11f_voice_dictating_into,
        collapsedAccessibilityHint = Wave11FText.Res(R.string.w11f_voice_shows_controls),
        expandedLabelAccessibilityLabelRes = if (!isError && destination != null) {
            R.string.w11f_voice_transcribed_destination
        } else {
            null
        },
        expandedLabelAccessibilityHint = Wave11FText.Res(R.string.w11f_voice_hides_controls),
        cancelAccessibilityLabel = Wave11FText.Res(
            if (isError) R.string.w11f_voice_dismiss_error else R.string.w11f_voice_cancel_dictation,
        ),
        trailingAction = trailingAction,
    )
}

/**
 * Process-wide dictation session registry backing [VoiceInputViewModel]'s single-session lock
 * and exposing observable state and controls for [GlobalVoiceInputControl] / [EdgeDictationPill].
 */
class GlobalVoiceInputRegistry {
    private val lock = Any()
    private var activeOwner: VoiceInputViewModel? = null
    private var displayedOwner: VoiceInputViewModel? = null
    private val _snapshot = MutableStateFlow(GlobalVoiceInputSnapshot())
    val snapshot: StateFlow<GlobalVoiceInputSnapshot> = _snapshot.asStateFlow()

    internal fun acquire(
        vm: VoiceInputViewModel,
        state: VoiceInputState,
        ownerKey: String?,
        label: String?,
        isAvailable: Boolean,
    ): Boolean = synchronized(lock) {
        if (activeOwner != null) return false
        activeOwner = vm
        displayedOwner = vm
        val focused = _snapshot.value.focusedOwners
        _snapshot.value = GlobalVoiceInputSnapshot(
            state = state,
            ownerKey = ownerKey,
            label = label,
            isAvailable = isAvailable,
            focusedOwners = focused,
            activeOwnerId = System.identityHashCode(vm),
        )
        true
    }

    internal fun isAnotherSessionActive(vm: VoiceInputViewModel): Boolean = synchronized(lock) {
        val current = activeOwner
        current != null && current !== vm
    }

    internal fun publish(
        vm: VoiceInputViewModel,
        state: VoiceInputState,
        ownerKey: String?,
        label: String?,
        isAvailable: Boolean,
    ) {
        synchronized(lock) {
            if (displayedOwner !== vm) return
            val focused = _snapshot.value.focusedOwners
            if (state.phase == VoicePhase.IDLE) {
                if (activeOwner !== vm) {
                    displayedOwner = null
                }
                _snapshot.value = GlobalVoiceInputSnapshot(
                    focusedOwners = focused,
                    activeOwnerId = activeOwner?.let { System.identityHashCode(it) },
                )
            } else {
                _snapshot.value = GlobalVoiceInputSnapshot(
                    state = state,
                    ownerKey = ownerKey,
                    label = label,
                    isAvailable = isAvailable,
                    focusedOwners = focused,
                    activeOwnerId = activeOwner?.let { System.identityHashCode(it) },
                )
            }
        }
    }

    internal fun releaseActive(vm: VoiceInputViewModel) {
        synchronized(lock) {
            if (activeOwner !== vm) return
            activeOwner = null
            if (displayedOwner === vm && vm.state.value.phase == VoicePhase.IDLE) {
                displayedOwner = null
                _snapshot.value = GlobalVoiceInputSnapshot(focusedOwners = _snapshot.value.focusedOwners)
            } else {
                _snapshot.value = _snapshot.value.copy(activeOwnerId = null)
            }
        }
    }

    fun setOwnerFocused(ownerKey: String, focused: Boolean) {
        synchronized(lock) {
            val current = _snapshot.value.focusedOwners
            val next = if (focused) current + ownerKey else current - ownerKey
            if (next != current) {
                _snapshot.value = _snapshot.value.copy(focusedOwners = next)
            }
        }
    }

    fun stopActive() {
        val target = synchronized(lock) { displayedOwner }
        target?.stopAndCommit()
    }

    fun cancelActive() {
        val target = synchronized(lock) { displayedOwner }
        target?.cancel()
    }

    fun retryActive() {
        val target = synchronized(lock) { displayedOwner }
        target?.start()
    }

    fun onAppBackground() {
        val target = synchronized(lock) { activeOwner }
        target?.onAppBackground()
    }

    companion object {
        val Default = GlobalVoiceInputRegistry()
    }
}
