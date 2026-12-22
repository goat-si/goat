package si.goat.mobile.features.voice

import android.os.SystemClock
import java.util.WeakHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.transformWhile
import kotlinx.coroutines.launch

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
    /** Counts the recording time. Without one the caller reports it through [onElapsed]. */
    private val clock: VoiceRecordingClock? = null,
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
        clock?.follow(registry)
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

/**
 * Reports whole recorded seconds to a [GlobalVoiceInputRegistry] while its session records.
 *
 * It belongs to the registry's session and not to a composer, so the time keeps counting in
 * [EdgeDictationPill] after the thread is left and restarts when the pill retries. The coroutine
 * ends when the session returns to idle, and one registry never has more than one.
 */
class VoiceRecordingClock(private val scope: CoroutineScope) {
    private val jobs = WeakHashMap<GlobalVoiceInputRegistry, Job>()

    fun follow(registry: GlobalVoiceInputRegistry) {
        if (jobs[registry]?.isActive == true) return
        jobs[registry] = scope.launch {
            registry.snapshot
                .map { it.ownerKey to it.state.phase }
                .distinctUntilChanged()
                // Idle still goes through, because only a newer value stops a count that is running.
                .transformWhile { current ->
                    emit(current)
                    current.second != VoicePhase.IDLE
                }
                .collectLatest { (ownerKey, phase) ->
                    if (phase == VoicePhase.RECORDING && ownerKey != null) {
                        countRecordingSeconds { registry.onElapsedForOwner(ownerKey, it) }
                    }
                }
        }
    }

    companion object {
        val Default = VoiceRecordingClock(CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate))
    }
}

/** Calls [onSecond] once per recorded second, up to the length at which capture stops by itself. */
internal suspend fun countRecordingSeconds(onSecond: (Double) -> Unit) {
    val startedAt = SystemClock.elapsedRealtime()
    var shown = 0L
    while (shown < VOICE_RECORDING_LIMIT_SECONDS) {
        delay(startedAt + (shown + 1) * 1_000L - SystemClock.elapsedRealtime())
        shown = ((SystemClock.elapsedRealtime() - startedAt) / 1_000L).coerceAtMost(VOICE_RECORDING_LIMIT_SECONDS.toLong())
        onSecond(shown.toDouble())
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
