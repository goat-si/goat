package si.goat.mobile.features.voice.live

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoicePhase

/**
 * A screen's live voice button. It opens the app's one call in [store], which [LiveVoiceCallHost] draws above
 * every screen, so the call outlives the screen that started it (RN `state/liveCall.ts`).
 */
@Stable
class LiveVoiceCallEntry(
    val target: LiveVoiceCallTarget,
    internal val store: LiveVoiceCallStore = LiveVoiceCallStore.Default,
    private val isDictating: () -> Boolean = { false },
    internal val createController: (CoroutineScope) -> LiveVoiceSessionController,
) {
    /**
     * Starts a call here, or shows the one already running elsewhere without a second microphone session. Dictation keeps
     * the microphone it has (RN `state/liveCall.ts:91-92`).
     */
    fun open() {
        if (isDictating()) return
        val call = store.open(target, createController)
        if (call.target.isSameAs(target) && !call.controller.snapshot.value.isActive) call.controller.start()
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
    return remember(coreClient, environmentId, targetRef, title, store, appContext, dictation) {
        val isDictating = { dictation.snapshot.value.state.phase !in setOf(VoicePhase.IDLE, VoicePhase.ERROR) }
        LiveVoiceCallEntry(LiveVoiceCallTarget(environmentId, targetRef, title), store, isDictating) { scope ->
            hostLiveVoiceController(appContext, coreClient, environmentId, targetRef, scope)
        }
    }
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
    )
    return HostBackedLiveVoiceSessionController(targetRef, wireClient, byokStore, scope, holder)
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}
