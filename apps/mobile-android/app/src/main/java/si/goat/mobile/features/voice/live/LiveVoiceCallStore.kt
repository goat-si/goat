package si.goat.mobile.features.voice.live

import android.os.SystemClock
import androidx.annotation.MainThread
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.dropWhile
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

data class LiveVoiceCallTarget(
    val environmentId: String,
    val targetRef: String,
    val title: String,
    /** The name of the computer the call runs on. */
    val computer: String? = null,
) {
    internal fun isSameAs(other: LiveVoiceCallTarget): Boolean =
        environmentId == other.environmentId && targetRef == other.targetRef

    /** The thread this call talks to. Null for a bot's chat, which has no thread page (RN liveReply.ts:155). */
    val threadId: String? get() = liveVoiceThreadId(targetRef)
}

data class LiveVoiceCall(
    val target: LiveVoiceCallTarget,
    val controller: LiveVoiceSessionController,
    val expanded: Boolean = true,
    internal val entry: LiveVoiceCallEntry,
    /** The person has not yet read what live voice shares from this computer, so nothing has started. */
    val awaitsPrivacyNotice: Boolean = false,
    /** When the call first connected, on [LiveVoiceCallStore.clockMs]. */
    val startedAtMs: Long? = null,
    internal val typed: LiveVoiceTypedDraft = LiveVoiceTypedDraft(),
)

/** A finished call. It holds no microphone, only the words, until the person closes it. */
data class LiveVoiceEndedCall(
    val target: LiveVoiceCallTarget,
    val durationMs: Long,
    val snapshot: LiveVoiceV2UiSnapshot,
    internal val entry: LiveVoiceCallEntry,
)

/** Why the live voice button did not open a call. */
enum class LiveVoiceNotice { DICTATION_HAS_MICROPHONE }

/**
 * The one live call of the app, aligned with RN `state/liveCall.ts`. The store owns the session's
 * coroutine scope, so leaving the thread screen minimizes the call and never ends it.
 *
 * To mount it, call [open] from a thread's or bot chat's live voice button, call [minimize] when that
 * screen goes away, and place [LiveVoiceCallHost] once above the navigation host. A controller
 * handed to the store must run on the given scope and must not be disposed by a screen.
 */
class LiveVoiceCallStore(
    private val newScope: () -> CoroutineScope = { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) },
    private val appLifecycle: () -> Lifecycle = { ProcessLifecycleOwner.get().lifecycle },
    internal val clockMs: () -> Long = SystemClock::elapsedRealtime,
) : DefaultLifecycleObserver {
    private val _call = MutableStateFlow<LiveVoiceCall?>(null)
    val call: StateFlow<LiveVoiceCall?> = _call.asStateFlow()

    private val _ended = MutableStateFlow<LiveVoiceEndedCall?>(null)

    /** The last call's words and length, until it is closed or another call opens. */
    val ended: StateFlow<LiveVoiceEndedCall?> = _ended.asStateFlow()

    private val _notice = MutableStateFlow<LiveVoiceNotice?>(null)
    val notice: StateFlow<LiveVoiceNotice?> = _notice.asStateFlow()

    private val _viewed = MutableStateFlow<LiveVoiceCallEntry?>(null)

    /** The conversation on screen. A call that runs elsewhere can be moved to it. */
    internal val viewed: StateFlow<LiveVoiceCallEntry?> = _viewed.asStateFlow()

    private var callScope: CoroutineScope? = null
    private var pairingScope: CoroutineScope? = null

    /**
     * Shows the call for [target]. A call that is still running elsewhere is shown instead, so a second
     * microphone session never starts.
     */
    @MainThread
    fun open(
        target: LiveVoiceCallTarget,
        createController: (CoroutineScope) -> LiveVoiceSessionController,
    ): LiveVoiceCall = open(LiveVoiceCallEntry(target, this, createController = createController))

    @MainThread
    internal fun open(entry: LiveVoiceCallEntry): LiveVoiceCall {
        _call.value?.let { current ->
            if (current.target.isSameAs(entry.target) || current.controller.snapshot.value.isActive) {
                return current.copy(expanded = true).also { _call.value = it }
            }
            end()
        }
        _ended.value = null
        _notice.value = null
        val scope = newScope()
        val opened = LiveVoiceCall(
            target = entry.target,
            controller = entry.createController(scope),
            entry = entry,
            awaitsPrivacyNotice = entry.needsPrivacyNotice(),
        )
        callScope = scope
        _call.value = opened
        appLifecycle().addObserver(this)
        scope.launch { followSession(opened.controller) }
        followPairing(entry)
        return opened
    }

    /** The person pressed Start. On the privacy notice, that is also how they accept it. */
    @MainThread
    fun startCall() {
        val current = _call.value ?: return
        if (current.entry.isDictating()) return explain(LiveVoiceNotice.DICTATION_HAS_MICROPHONE)
        if (current.awaitsPrivacyNotice) {
            current.entry.acceptPrivacyNotice()
            _call.value = current.copy(awaitsPrivacyNotice = false)
        }
        current.controller.start()
    }

    @MainThread
    fun retry() {
        val current = _call.value ?: return
        if (current.entry.isDictating()) return explain(LiveVoiceNotice.DICTATION_HAS_MICROPHONE)
        current.controller.retry()
    }

    @MainThread
    fun expand() {
        _call.value = _call.value?.copy(expanded = true)
    }

    /** Folds the call into the pill. A call that never started, or is over, just goes away. */
    @MainThread
    fun minimize() {
        val current = _call.value ?: return
        if (current.controller.snapshot.value.sessionState == LiveVoiceV2SessionState.IDLE) {
            end()
        } else {
            _call.value = current.copy(expanded = false)
        }
    }

    /** Ends the call and leaves nothing behind. */
    @MainThread
    fun end() {
        closeSummary()
        val current = _call.value ?: return
        _call.value = null
        appLifecycle().removeObserver(this)
        current.controller.dispose()
        callScope?.cancel()
        callScope = null
        stopFollowingPairing()
    }

    /** Ends the call and keeps its words on screen. A call that never connected has none (RN `endLiveCall(true)`). */
    @MainThread
    fun hangUp() {
        val current = _call.value ?: return
        val startedAt = current.startedAtMs
        val last = current.controller.snapshot.value
        val summary = if (startedAt == null) null else LiveVoiceEndedCall(
            target = current.target,
            durationMs = clockMs() - startedAt,
            snapshot = last.copy(
                sessionState = LiveVoiceV2SessionState.IDLE,
                // An open question ends with the call: the host is told it was declined.
                workCards = last.workCards.filterNot { it.isOpenRequest || it.isRunning },
                error = null,
                actions = null,
            ),
            entry = current.entry,
        )
        end()
        _ended.value = summary
        if (summary != null) followPairing(summary.entry)
    }

    @MainThread
    fun closeSummary() {
        _ended.value = null
        if (_call.value == null) stopFollowingPairing()
    }

    @MainThread
    fun callAgain() {
        _ended.value?.entry?.open()
    }

    /**
     * Ends the running call and starts one with [entry]. The person always asks for this: a call never follows them to
     * another conversation by itself, since its recent messages go to the voice provider.
     */
    @MainThread
    internal fun moveTo(entry: LiveVoiceCallEntry) {
        val current = _call.value ?: return
        if (current.target.isSameAs(entry.target)) return expand()
        val before = current.controller.snapshot.value
        end()
        val moved = open(entry)
        if (before.isMutedByPerson) moved.controller.toggleMute()
        if (before.audioRoute?.output == LiveVoiceAudioOutput.EARPIECE) {
            moved.controller.snapshot.value.actions?.setSpeakerOn(false)
        }
        if (!moved.awaitsPrivacyNotice) moved.controller.start()
    }

    @MainThread
    internal fun view(entry: LiveVoiceCallEntry) {
        _viewed.value = entry
        val current = _call.value ?: return
        // A thread is often named after the call began.
        if (current.target.isSameAs(entry.target) && current.target != entry.target) {
            _call.value = current.copy(target = entry.target, entry = entry)
        }
    }

    @MainThread
    internal fun leave(entry: LiveVoiceCallEntry) {
        if (_viewed.value === entry) _viewed.value = null
    }

    @MainThread
    fun explain(notice: LiveVoiceNotice) {
        _notice.value = notice
    }

    @MainThread
    fun dismissNotice() {
        _notice.value = null
    }

    /** Leaving the app or locking the phone does not hang up. The call goes on without hearing anything until the person returns. */
    override fun onStop(owner: LifecycleOwner) {
        _call.value?.controller?.onBackground()
    }

    override fun onStart(owner: LifecycleOwner) {
        _call.value?.controller?.onForeground()
    }

    /** A computer removed from this phone takes its call and the call's words along. One that is only offline keeps them. */
    private fun followPairing(entry: LiveVoiceCallEntry) {
        stopFollowingPairing()
        val isPaired = entry.isPaired ?: return
        pairingScope = newScope().also { scope ->
            scope.launch {
                isPaired.dropWhile { !it }.first { !it }
                end()
            }
        }
    }

    private fun stopFollowingPairing() {
        pairingScope?.cancel()
        pairingScope = null
    }

    private suspend fun followSession(controller: LiveVoiceSessionController) {
        var started = false
        controller.snapshot.map { it.sessionState }.distinctUntilChanged().collect { state ->
            val current = _call.value?.takeIf { it.controller === controller } ?: return@collect
            when (state) {
                // It ended by itself, for example on the computer. Its words stay, so it does not just vanish.
                // A call that never connected has none. Its open card stays, so the person can start it again after
                // turning the microphone on in Settings.
                LiveVoiceV2SessionState.IDLE -> if (started && (current.startedAtMs != null || !current.expanded)) hangUp()
                // A failure needs words and a way to retry, which the pill has no room for.
                LiveVoiceV2SessionState.ERROR -> expand()
                LiveVoiceV2SessionState.CONNECTING, LiveVoiceV2SessionState.RECONNECTING -> started = true
                LiveVoiceV2SessionState.LISTENING, LiveVoiceV2SessionState.THINKING, LiveVoiceV2SessionState.SPEAKING -> {
                    started = true
                    if (current.startedAtMs == null) _call.value = current.copy(startedAtMs = clockMs())
                }
            }
        }
    }

    companion object {
        val Default = LiveVoiceCallStore()
    }
}
