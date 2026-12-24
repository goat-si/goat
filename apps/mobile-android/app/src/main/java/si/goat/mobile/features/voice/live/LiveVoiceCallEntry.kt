package si.goat.mobile.features.voice.live

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.findActivity

/** Remembers on which computers the person has read what live voice shares (RN `liveVoiceConsent`). */
interface LiveVoicePrivacyRecord {
    fun isAccepted(environmentId: String): Boolean
    fun accept(environmentId: String)
}

internal class PreferencesLiveVoicePrivacyRecord(context: Context) : LiveVoicePrivacyRecord {
    private val preferences = context.applicationContext.getSharedPreferences("goat_live_voice_privacy", Context.MODE_PRIVATE)

    override fun isAccepted(environmentId: String): Boolean = preferences.getBoolean(environmentId, false)

    override fun accept(environmentId: String) = preferences.edit().putBoolean(environmentId, true).apply()
}

/**
 * A screen's live voice button. It opens the app's one call in [store], which [LiveVoiceCallHost] draws above
 * every screen, so the call outlives the screen that started it (RN `state/liveCall.ts`).
 */
@Stable
class LiveVoiceCallEntry(
    val target: LiveVoiceCallTarget,
    internal val store: LiveVoiceCallStore = LiveVoiceCallStore.Default,
    internal val isDictating: () -> Boolean = { false },
    private val privacy: LiveVoicePrivacyRecord? = null,
    /** Whether the call's computer is still on this phone, online or not. Null when nobody can tell. */
    internal val isPaired: Flow<Boolean>? = null,
    internal val createController: (CoroutineScope) -> LiveVoiceSessionController,
) {
    /**
     * Starts a call here, or shows the one already running elsewhere without a second microphone session. Dictation keeps
     * the microphone it has (RN `state/liveCall.ts:91-92`), and the person is told so. The first call to a computer waits
     * for the privacy notice.
     */
    fun open() {
        if (isDictating()) return store.explain(LiveVoiceNotice.DICTATION_HAS_MICROPHONE)
        val call = store.open(this)
        if (call.awaitsPrivacyNotice) return
        if (call.target.isSameAs(target) && !call.controller.snapshot.value.isActive) call.controller.start()
    }

    internal fun needsPrivacyNotice(): Boolean = privacy?.isAccepted(target.environmentId) == false

    internal fun acceptPrivacyNotice() {
        privacy?.accept(target.environmentId)
    }
}

/**
 * Remembers the entry for one thread or bot chat. Leaving the screen, or switching it to another conversation, folds
 * the call into the pill. Rotation recreates the activity without leaving the screen, so the card stays open then.
 */
@Composable
internal fun rememberLiveVoiceCallEntry(
    coreClient: GoatCoreClient,
    environmentId: String,
    targetRef: String,
    title: String,
    store: LiveVoiceCallStore = LiveVoiceCallStore.Default,
): LiveVoiceCallEntry {
    val context = LocalContext.current
    DisposableEffect(store, environmentId, targetRef) {
        onDispose { if (context.findActivity()?.isChangingConfigurations != true) store.minimize() }
    }
    val appContext = context.applicationContext
    val dictation = LocalGlobalVoiceInputRegistry.current
    val computer = rememberComputerName(coreClient, environmentId)
    val entry = remember(coreClient, environmentId, targetRef, title, computer, store, appContext, dictation) {
        val isDictating = { dictation.snapshot.value.state.phase !in setOf(VoicePhase.IDLE, VoicePhase.ERROR) }
        LiveVoiceCallEntry(
            LiveVoiceCallTarget(environmentId, targetRef, title, computer), store, isDictating,
            PreferencesLiveVoicePrivacyRecord(appContext),
            coreClient.workspace.map { it.hosts.any { host -> host.id == environmentId } },
        ) { scope -> hostLiveVoiceController(appContext, coreClient, environmentId, targetRef, scope) }
    }
    DisposableEffect(entry) {
        store.view(entry)
        onDispose { store.leave(entry) }
    }
    return entry
}

@Composable
private fun rememberComputerName(coreClient: GoatCoreClient, environmentId: String): String? {
    fun name(workspace: WorkspaceSnapshot): String? =
        workspace.hosts.firstOrNull { it.id == environmentId }?.name?.takeIf(String::isNotBlank)
    val names = remember(coreClient, environmentId) { coreClient.workspace.map(::name).distinctUntilChanged() }
    return names.collectAsStateWithLifecycle(initialValue = name(coreClient.workspace.value)).value
}

/** True while any call runs: the button then opens it instead of starting one (RN `LivePrimaryAction.tsx:32-34`). */
@Composable
internal fun rememberLiveVoiceCallRunning(store: LiveVoiceCallStore = LiveVoiceCallStore.Default): Boolean {
    val call by store.call.collectAsStateWithLifecycle()
    return rememberLiveVoiceActive(call?.controller)
}

/** True while the full call card covers the screen. */
@Composable
internal fun rememberLiveVoiceCallExpanded(store: LiveVoiceCallStore = LiveVoiceCallStore.Default): Boolean {
    val call by store.call.collectAsStateWithLifecycle()
    return call?.expanded == true
}

private fun hostLiveVoiceController(
    appContext: Context,
    coreClient: GoatCoreClient,
    environmentId: String,
    targetRef: String,
    scope: CoroutineScope,
): LiveVoiceSessionController {
    val byokStore = runCatching { LiveVoiceV2ByokStore.open(appContext) }
        .getOrElse { LiveVoiceV2ByokStore(InMemoryLiveVoiceSecretStore()) }
    val wireClient = hostLiveVoiceWireClient(coreClient, environmentId)
    val holder = LiveVoiceV2StateHolder(
        wireClient = wireClient,
        byokStore = byokStore,
        audioBridge = AndroidLiveVoiceAudioEngine(appContext),
        scope = scope,
        webRtc = { readsProvider -> WebViewLiveVoicePeer(appContext, readsProvider) },
        conversation = liveVoiceConversationThreadId(targetRef)?.let { ThreadLiveVoiceConversation(coreClient, environmentId, it) },
        speaker = { AndroidLiveVoiceSpeaker(appContext) },
    )
    return HostBackedLiveVoiceSessionController(targetRef, wireClient, byokStore, scope, holder)
}
