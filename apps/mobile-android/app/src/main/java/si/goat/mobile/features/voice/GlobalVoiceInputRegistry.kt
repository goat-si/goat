package si.goat.mobile.features.voice

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.resolve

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
 * Process-wide (or app-root) dictation owner and session registry driving [GlobalVoiceInputControl]
 * and [EdgeDictationPill], aligned with RN `VoiceInputProvider.tsx:64-90,178-207` and
 * `voiceInputSession.ts:52-98`.
 *
 * Active dictation sessions belong here rather than to per-thread view models so navigating away
 * from a thread keeps recording alive and lets [EdgeDictationPill] finish, cancel, or retry it.
 */
class GlobalVoiceInputRegistry(
    private val teardownScope: CoroutineScope = applicationScope,
) {
    private val lock = Any()
    private var activeOwner: VoiceSessionHandle? = null
    private var displayedOwner: VoiceSessionHandle? = null
    private var hostedSessionRef: HostedVoiceInputSession? = null
    private val draftBindings = mutableMapOf<String, VoiceDraftBinding>()
    private val deferredUnregisterDrafts = mutableMapOf<String, VoiceDraftBinding>()
    private val _snapshot = MutableStateFlow(GlobalVoiceInputSnapshot())
    val snapshot: StateFlow<GlobalVoiceInputSnapshot> = _snapshot.asStateFlow()

    fun registerDraft(ownerKey: String, draft: VoiceDraftBinding): () -> Unit {
        synchronized(lock) {
            draftBindings[ownerKey] = draft
            deferredUnregisterDrafts.remove(ownerKey)
        }
        return { unregisterDraft(ownerKey, draft) }
    }

    fun unregisterDraft(ownerKey: String, draft: VoiceDraftBinding? = null) {
        synchronized(lock) {
            if (draft == null || draftBindings[ownerKey] === draft) {
                draftBindings.remove(ownerKey)
            }
            if (draft == null || deferredUnregisterDrafts[ownerKey] === draft) {
                deferredUnregisterDrafts.remove(ownerKey)
            }
        }
    }

    fun isDraftRegistered(ownerKey: String): Boolean = synchronized(lock) {
        ownerKey in draftBindings
    }

    internal fun resolveDraft(ownerKey: String): VoiceDraftBinding? = synchronized(lock) {
        draftBindings[ownerKey]
    }

    internal fun deferUnregisterDraftUntilIdle(ownerKey: String, draft: VoiceDraftBinding) {
        synchronized(lock) {
            if (draftBindings[ownerKey] !== draft) return
            val current = _snapshot.value
            val isCurrentOwner = current.ownerKey == ownerKey && current.state.phase != VoicePhase.IDLE
            if (isCurrentOwner) {
                deferredUnregisterDrafts[ownerKey] = draft
            } else {
                draftBindings.remove(ownerKey)
                deferredUnregisterDrafts.remove(ownerKey)
            }
        }
    }

    internal fun onOwnerReturnedIdle(ownerKey: String) {
        synchronized(lock) {
            cleanupDeferredDraftLocked(ownerKey)
        }
    }

    fun startSession(
        ownerKey: String,
        transcriber: VoiceTranscriber?,
        locale: String = "auto",
        location: VoiceLocation = VoiceLocation.ThisDevice,
        label: String? = null,
    ) {
        val session = getOrCreateHostedSession()
        session.start(
            VoiceSessionTarget(
                ownerKey = ownerKey,
                transcriber = transcriber,
                locale = locale,
                location = location,
                label = label,
            ),
        )
    }

    fun stopForOwner(ownerKey: String) {
        val session = synchronized(lock) { hostedSessionRef }
        session?.stopForOwner(ownerKey)
    }

    fun stopAndSendForOwner(ownerKey: String, onSend: () -> Unit) {
        val session = synchronized(lock) { hostedSessionRef }
        session?.stopAndSendForOwner(ownerKey, onSend)
    }

    fun cancelForOwner(ownerKey: String) {
        val session = synchronized(lock) { hostedSessionRef }
        session?.cancelForOwner(ownerKey)
    }

    fun onElapsedForOwner(ownerKey: String, seconds: Double) {
        val session = synchronized(lock) { hostedSessionRef }
        session?.onElapsedForOwner(ownerKey, seconds)
    }

    fun onMeterForOwner(ownerKey: String, db: Double?) {
        val session = synchronized(lock) { hostedSessionRef }
        session?.onMeterForOwner(ownerKey, db)
    }

    fun stateForOwner(ownerKey: String): VoiceInputState {
        val current = _snapshot.value
        return if (current.ownerKey == ownerKey) current.state else VoiceInputState()
    }

    fun isAvailableForOwner(ownerKey: String, hasTranscriber: Boolean): Boolean = synchronized(lock) {
        val otherBusy = activeOwner != null && _snapshot.value.ownerKey != ownerKey
        resolveVoiceInputAvailability(
            hasTranscriber = hasTranscriber,
            otherSessionActive = otherBusy,
        )
    }

    internal fun acquire(
        handle: VoiceSessionHandle,
        state: VoiceInputState,
        ownerKey: String?,
        label: String?,
        isAvailable: Boolean,
    ): Boolean = synchronized(lock) {
        if (activeOwner != null) return false
        val previousOwnerKey = _snapshot.value.ownerKey
        if (previousOwnerKey != null && previousOwnerKey != ownerKey) {
            cleanupDeferredDraftLocked(previousOwnerKey)
        }
        activeOwner = handle
        displayedOwner = handle
        val focused = _snapshot.value.focusedOwners
        _snapshot.value = GlobalVoiceInputSnapshot(
            state = state,
            ownerKey = ownerKey,
            label = label,
            isAvailable = isAvailable,
            focusedOwners = focused,
            activeOwnerId = System.identityHashCode(handle),
        )
        true
    }

    internal fun isAnotherSessionActive(handle: VoiceSessionHandle): Boolean = synchronized(lock) {
        val current = activeOwner
        current != null && current !== handle
    }

    internal fun publish(
        handle: VoiceSessionHandle,
        state: VoiceInputState,
        ownerKey: String?,
        label: String?,
        isAvailable: Boolean,
    ) {
        synchronized(lock) {
            if (displayedOwner !== handle) return
            val focused = _snapshot.value.focusedOwners
            if (state.phase == VoicePhase.IDLE) {
                if (activeOwner !== handle) {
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

    internal fun publishErrorIfIdle(
        handle: VoiceSessionHandle,
        state: VoiceInputState,
        ownerKey: String?,
        label: String?,
        isAvailable: Boolean,
    ) {
        synchronized(lock) {
            if (activeOwner != null && activeOwner !== handle) return
            val previousOwnerKey = _snapshot.value.ownerKey
            if (previousOwnerKey != null && previousOwnerKey != ownerKey) {
                cleanupDeferredDraftLocked(previousOwnerKey)
            }
            displayedOwner = handle
            _snapshot.value = GlobalVoiceInputSnapshot(
                state = state,
                ownerKey = ownerKey,
                label = label,
                isAvailable = isAvailable,
                focusedOwners = _snapshot.value.focusedOwners,
                activeOwnerId = activeOwner?.let { System.identityHashCode(it) },
            )
        }
    }

    internal fun releaseActive(handle: VoiceSessionHandle) {
        synchronized(lock) {
            if (activeOwner !== handle) return
            activeOwner = null
            if (displayedOwner === handle && handle.currentPhase == VoicePhase.IDLE) {
                displayedOwner = null
                _snapshot.value = GlobalVoiceInputSnapshot(focusedOwners = _snapshot.value.focusedOwners)
            } else {
                _snapshot.value = _snapshot.value.copy(activeOwnerId = null)
            }
        }
    }

    fun setOwnerFocused(ownerKey: String, focused: Boolean) {
        val session = synchronized(lock) {
            val current = _snapshot.value.focusedOwners
            val next = if (focused) current + ownerKey else current - ownerKey
            if (next != current) {
                _snapshot.value = _snapshot.value.copy(focusedOwners = next)
            }
            hostedSessionRef
        }
        session?.onOwnerFocusChanged(ownerKey, focused)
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
        target?.retry()
    }

    fun onAppBackground() {
        val target = synchronized(lock) { activeOwner }
        target?.onAppBackground()
    }

    /**
     * Tears down the active dictation session on app-root disposal, aligned with RN
     * `VoiceInputProvider.tsx:198-207`.
     */
    fun dispose() {
        val targets = synchronized(lock) {
            buildSet {
                activeOwner?.let(::add)
                displayedOwner?.let(::add)
                hostedSessionRef?.let(::add)
            }
        }
        targets.forEach { it.dispose() }
        synchronized(lock) {
            draftBindings.clear()
            deferredUnregisterDrafts.clear()
        }
    }

    private fun getOrCreateHostedSession(): HostedVoiceInputSession = synchronized(lock) {
        hostedSessionRef ?: HostedVoiceInputSession(this, teardownScope).also {
            hostedSessionRef = it
        }
    }

    private fun cleanupDeferredDraftLocked(ownerKey: String) {
        val deferred = deferredUnregisterDrafts.remove(ownerKey) ?: return
        if (draftBindings[ownerKey] === deferred) {
            draftBindings.remove(ownerKey)
        }
    }

    companion object {
        private val applicationScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val Default = GlobalVoiceInputRegistry()
    }
}
