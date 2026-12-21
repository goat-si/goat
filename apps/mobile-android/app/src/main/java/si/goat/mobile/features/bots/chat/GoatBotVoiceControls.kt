package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.GraphicEq
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceInputBar
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.live.LiveV2AudioFormat
import si.goat.mobile.features.voice.live.LiveV2Offer
import si.goat.mobile.features.voice.live.LiveVoiceAudioBridge
import si.goat.mobile.features.voice.live.LiveVoiceByokProvider
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2Overlay
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2UiSnapshot
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voice.live.buildLiveV2TargetRef

/**
 * Remembered [VoiceDraftBinding] connecting the GOAT Bot composer's draft text to
 * [VoiceInputBar] and [LocalGlobalVoiceInputRegistry] (RN `useGoatBotDictation.ts`).
 */
internal class GoatBotVoiceDraftBinding(
    private val ownerKey: String,
) : VoiceDraftBinding {
    private var currentText: String = ""
    private var currentOnChange: (String) -> Unit = {}
    private var revision: Long = 0L

    fun sync(text: String, onChange: (String) -> Unit) {
        if (text != currentText) {
            currentText = text
            revision += 1L
        }
        currentOnChange = onChange
    }

    override fun capture(): VoiceDraftSnapshot {
        val caret = currentText.length
        return VoiceDraftSnapshot(
            ownerKey = ownerKey,
            text = currentText,
            selectionStart = caret,
            selectionEnd = caret,
            revision = revision,
        )
    }

    override fun commit(text: String, caret: Int) {
        currentText = text
        revision += 1L
        currentOnChange(text)
    }
}

internal fun goatBotDictationOwnerKey(environmentId: String?, threadId: String?): String =
    "bot:${environmentId.orEmpty()}:${threadId.orEmpty()}"

/**
 * Embedded dictation control for [GoatBotComposerBar] matching RN `GoatBotComposer.tsx:397-410`
 * and `Wave11FDictationControl`.
 */
@Composable
internal fun GoatBotDictationControl(
    environmentId: String?,
    threadId: String?,
    botName: String,
    transcriber: VoiceTranscriber,
    draftText: String,
    disabled: Boolean,
    isFocused: Boolean,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val ownerKey = goatBotDictationOwnerKey(environmentId, threadId)
    val binding = remember(ownerKey) { GoatBotVoiceDraftBinding(ownerKey) }
    binding.sync(draftText, onDraftChange)
    VoiceInputBar(
        ownerKey = ownerKey,
        draft = binding,
        onSend = onSend,
        showIdleSend = false,
        transcriber = transcriber,
        label = botName,
        disabled = disabled,
        isFocused = isFocused,
        unregisterDraftOnDispose = true,
        registry = LocalGlobalVoiceInputRegistry.current,
        embedded = true,
        modifier = modifier,
    )
}

@Composable
internal fun isGoatBotDictationActive(environmentId: String?, threadId: String?): Boolean {
    val snapshot by LocalGlobalVoiceInputRegistry.current.snapshot.collectAsStateWithLifecycle()
    return snapshot.ownerKey == goatBotDictationOwnerKey(environmentId, threadId) &&
        snapshot.state.phase != VoicePhase.IDLE
}

/**
 * Empty-draft LiveVoiceV2 primary trigger button matching RN `LivePrimaryAction` in
 * `GoatBotComposer.tsx:419-435` with Recessed Precision tactile monochrome geometry.
 */
@Composable
internal fun GoatBotLiveVoiceTriggerButton(
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val fill = if (enabled) colors.primary else colors.foregroundMuted
    Box(
        modifier = modifier
            .sizeIn(
                minWidth = GoatLayout.MinTouchTarget,
                minHeight = GoatLayout.MinTouchTarget,
            )
            .clip(CircleShape)
            .alpha(if (enabled) 1f else 0.5f)
            .semantics { contentDescription = "Start live voice" }
            .clickable(
                enabled = enabled,
                role = Role.Button,
                onClickLabel = "Start live voice",
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(GoatLayout.ComposerActionCircle)
                .clip(CircleShape)
                .background(fill),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Rounded.GraphicEq,
                contentDescription = null,
                tint = colors.onPrimary,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

/** Optional LiveVoiceV2 session controller attached by the host screen or tests (`S1-04`). */
interface GoatBotLiveVoiceController {
    val snapshot: kotlinx.coroutines.flow.StateFlow<LiveVoiceV2UiSnapshot>
    fun start()
    fun stop()
    fun toggleMute()
    fun bargeIn()
    fun retry()
    fun selectByokProvider(provider: LiveVoiceByokProvider)
    fun saveByokKey(provider: LiveVoiceByokProvider, key: String)
    fun removeByokKey(provider: LiveVoiceByokProvider)
    fun dispose() = Unit
}

/**
 * Production [GoatBotLiveVoiceController] backed by [LiveVoiceV2StateHolder], [LiveVoiceV2WireClient],
 * and [LiveVoiceV2ByokStore] bound to `(environmentId, threadId, botId)` (`S1-04`).
 */
internal class HostBackedGoatBotLiveVoiceController(
    private val targetRef: String,
    private val wireClient: LiveVoiceV2WireClient,
    private val byokStore: LiveVoiceV2ByokStore,
    private val scope: CoroutineScope,
    internal val stateHolder: LiveVoiceV2StateHolder,
) : GoatBotLiveVoiceController {
    override val snapshot = stateHolder.state

    override fun start() {
        val offer = when (byokStore.state.value.selectedProvider) {
            LiveVoiceByokProvider.GEMINI -> LiveV2Offer.GeminiPcm(
                format = LiveV2AudioFormat.PCM16,
                sampleRateHz = 16_000,
            )
            else -> LiveV2Offer.LocalStt(
                format = LiveV2AudioFormat.PCM16,
                sampleRateHz = 16_000,
            )
        }
        stateHolder.start(targetRef = targetRef, offer = offer)
    }

    override fun stop() = stateHolder.stop()

    override fun toggleMute() = stateHolder.toggleMute()

    override fun bargeIn() = stateHolder.bargeIn()

    override fun retry() = stateHolder.retry()

    override fun selectByokProvider(provider: LiveVoiceByokProvider) = byokStore.selectProvider(provider)

    override fun saveByokKey(provider: LiveVoiceByokProvider, key: String) {
        scope.launch { byokStore.syncKeyToHostVault(wireClient, provider, key) }
    }

    override fun removeByokKey(provider: LiveVoiceByokProvider) {
        scope.launch { byokStore.removeKeyFromHostVault(wireClient, provider) }
    }

    override fun dispose() = stateHolder.dispose()
}

private class InMemoryBotLiveVoiceSecretStore : SecureSecretStore {
    private val values = mutableMapOf<String, String>()
    override fun contains(key: String): Boolean = synchronized(values) { values.containsKey(key) }
    override fun getString(key: String): String? = synchronized(values) { values[key] }
    override fun putString(key: String, value: String): Boolean = synchronized(values) {
        values[key] = value
        true
    }
    override fun remove(key: String): Boolean = synchronized(values) {
        values.remove(key) != null
    }
}

private class BotLiveVoiceHostHttpTransport(
    private val hostRpc: LiveViewHostRpc?,
    private val environmentId: String,
) : LiveVoiceHttpTransport {
    override suspend fun request(
        method: String,
        path: String,
        contentType: String?,
        body: ByteArray?,
    ): LiveVoiceHttpResponse {
        val rpc = hostRpc ?: return LiveVoiceHttpResponse(503, """{"error":"offline"}""".toByteArray())
        val result = when (method.uppercase()) {
            "GET" -> rpc.performDeviceHttpGet(environmentId, path)
            else -> rpc.performDeviceHttpPost(environmentId, path, body?.toString(Charsets.UTF_8).orEmpty())
        }
        return when (result) {
            is CoreValueResult.Success -> LiveVoiceHttpResponse(200, result.value.toByteArray(), "application/json")
            is CoreValueResult.Failure -> LiveVoiceHttpResponse(
                status = if (result.isUnavailable) 503 else 400,
                body = result.message.toByteArray(),
            )
        }
    }
}

private object BotLiveVoiceWsUnavailableTransport : LiveVoiceWebSocketTransport {
    override suspend fun connect(path: String): LiveVoiceWebSocketConnection =
        throw IllegalStateException("Live voice WebSocket transport is unavailable for $path.")
}

private class BotLiveVoiceAudioBridge : LiveVoiceAudioBridge {
    override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean = false
    override fun setCaptureMuted(muted: Boolean) = Unit
    override fun stopCapture() = Unit
    override fun playAudioChunk(pcm16Bytes: ByteArray) = Unit
    override fun cutPlayback() = Unit
    override fun releaseAll() = Unit
}

/**
 * Creates a remembered production [GoatBotLiveVoiceController] for `(environmentId, threadId, botId)`,
 * automatically observing lifecycle (`ON_STOP` audio teardown) and disposing on leave (`S1-04`).
 */
@Composable
internal fun rememberGoatBotLiveVoiceController(
    coreClient: GoatCoreClient,
    environmentId: String?,
    threadId: String?,
    botId: String?,
): GoatBotLiveVoiceController? {
    val env = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    val tid = threadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    val appContext = LocalContext.current.applicationContext
    val scope: CoroutineScope = rememberCoroutineScope()
    val lifecycleOwner = LocalLifecycleOwner.current
    val targetRef = remember(botId, tid) {
        val cleanBot = botId?.trim()?.takeIf { it.isNotEmpty() }
        buildLiveV2TargetRef(tid, cleanBot) ?: if (cleanBot != null) "bot:$cleanBot:$tid" else "thread:$tid"
    }
    val controller = remember(coreClient, env, targetRef, appContext, scope) {
        val byokStore = runCatching { LiveVoiceV2ByokStore.open(appContext) }
            .getOrElse { LiveVoiceV2ByokStore(InMemoryBotLiveVoiceSecretStore()) }
        val wireClient = LiveVoiceV2WireClient(
            http = BotLiveVoiceHostHttpTransport(coreClient as? LiveViewHostRpc, env),
            webSocket = BotLiveVoiceWsUnavailableTransport,
        )
        val holder = LiveVoiceV2StateHolder(
            wireClient = wireClient,
            byokStore = byokStore,
            audioBridge = BotLiveVoiceAudioBridge(),
            scope = scope,
        )
        HostBackedGoatBotLiveVoiceController(targetRef, wireClient, byokStore, scope, holder)
    }
    DisposableEffect(controller, lifecycleOwner) {
        lifecycleOwner.lifecycle.addObserver(controller.stateHolder)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(controller.stateHolder)
            controller.dispose()
        }
    }
    return controller
}

@Composable
internal fun GoatBotLiveVoiceOverlayCard(
    controller: GoatBotLiveVoiceController,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val snap by controller.snapshot.collectAsStateWithLifecycle()
    Box(modifier = modifier.padding(horizontal = GoatLayout.ComposerScreenInset, vertical = 6.dp)) {
        LiveVoiceV2Overlay(
            snapshot = snap,
            onStart = controller::start,
            onStop = {
                controller.stop()
                onDismiss()
            },
            onToggleMute = controller::toggleMute,
            onBargeIn = controller::bargeIn,
            onRetry = controller::retry,
            onSelectByokProvider = controller::selectByokProvider,
            onSaveByokKey = controller::saveByokKey,
            onRemoveByokKey = controller::removeByokKey,
        )
    }
}
