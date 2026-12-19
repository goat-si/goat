package si.goat.mobile.features.voiceinput

import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.StateFlow

/**
 * Lightweight composer-scoped view over the hoisted [GlobalVoiceInputRegistry] session, aligned
 * with RN `useVoiceInputController.ts:12-112`.
 *
 * Does not own the recorder or dictation lifecycle: leaving a thread calls [detach], which
 * unfocuses [ownerKey] and clears any pending Stop-and-send without stopping active recording so
 * [EdgeDictationPill] stays active.
 */
class VoiceComposerController(
    val ownerKey: String,
    private val draft: VoiceDraftBinding,
    private val transcriber: VoiceTranscriber? = defaultVoiceTranscriber(),
    private val locale: String = "auto",
    private val location: VoiceLocation = VoiceLocation.ThisDevice,
    private val onSend: (() -> Unit)? = null,
    private val label: String? = null,
    private val registry: GlobalVoiceInputRegistry = GlobalVoiceInputRegistry.Default,
) {
    val state: StateFlow<VoiceInputState> = MappedStateFlow(registry.snapshot) { snapshot ->
        if (snapshot.ownerKey == ownerKey) snapshot.state else VoiceInputState()
    }

    val isAvailable: Boolean
        get() = registry.isAvailableForOwner(ownerKey, hasTranscriber = transcriber != null)

    private var unregisterHandle: (() -> Unit)? = null

    fun attach(focused: Boolean = true) {
        if (unregisterHandle == null) {
            unregisterHandle = registry.registerDraft(ownerKey, draft)
        }
        registry.setOwnerFocused(ownerKey, focused)
    }

    fun setFocused(focused: Boolean) {
        registry.setOwnerFocused(ownerKey, focused)
    }

    /**
     * Detaches this composer view when leaving a screen without stopping active dictation.
     *
     * When [unregisterDraft] is false (for drafts backed by a hoisted store such as
     * `ThreadDraftStore`), the draft binding stays registered while this owner's session is
     * active or showing an error so finishing/retrying from [EdgeDictationPill] commits into it,
     * and is cleaned up once the session returns to idle. When [unregisterDraft] is true
     * (ephemeral composer), the binding is unregistered immediately so finish/retry follow RN's
     * gone-composer rules.
     */
    fun detach(unregisterDraft: Boolean = false) {
        registry.setOwnerFocused(ownerKey, false)
        if (unregisterDraft) {
            unregisterHandle?.invoke()
            unregisterHandle = null
        } else {
            registry.deferUnregisterDraftUntilIdle(ownerKey, draft)
            unregisterHandle = null
        }
    }

    fun start() {
        if (unregisterHandle == null && !registry.isDraftRegistered(ownerKey)) {
            unregisterHandle = registry.registerDraft(ownerKey, draft)
        }
        registry.startSession(
            ownerKey = ownerKey,
            transcriber = transcriber,
            locale = locale,
            location = location,
            label = label,
        )
    }

    fun stopAndCommit() {
        registry.stopForOwner(ownerKey)
    }

    fun stopAndSend(send: (() -> Unit)? = onSend) {
        if (send == null) return
        registry.stopAndSendForOwner(ownerKey, send)
    }

    fun cancel() {
        registry.cancelForOwner(ownerKey)
    }

    fun onElapsed(seconds: Double) {
        registry.onElapsedForOwner(ownerKey, seconds)
    }

    fun onMeter(db: Double?) {
        registry.onMeterForOwner(ownerKey, db)
    }
}

private class MappedStateFlow<T, R>(
    private val upstream: StateFlow<T>,
    private val transform: (T) -> R,
) : StateFlow<R> {
    override val replayCache: List<R>
        get() = listOf(value)

    override val value: R
        get() = transform(upstream.value)

    override suspend fun collect(collector: FlowCollector<R>): Nothing {
        var hasLast = false
        var last: R? = null
        upstream.collect { item ->
            val mapped = transform(item)
            if (!hasLast || mapped != last) {
                hasLast = true
                last = mapped
                collector.emit(mapped)
            }
        }
    }
}
