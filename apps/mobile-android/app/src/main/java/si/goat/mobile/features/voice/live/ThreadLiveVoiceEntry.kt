package si.goat.mobile.features.voice.live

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
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

/**
 * Shared Live Voice v2 session controller contract used by both Thread Detail (`P1-C10`)
 * and GOAT Bot Chat (`P0-C9`).
 */
interface LiveVoiceSessionController {
    val snapshot: StateFlow<LiveVoiceV2UiSnapshot>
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

internal class InMemoryLiveVoiceSecretStore : SecureSecretStore {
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

private val HTTP_STATUS_REGEX = Regex("""\bHTTP\s+(\d{3})\b""")

/**
 * Optional process-level registry allowing method-preserving Pen HTTP (`LivePenHttp.send`) to
 * handle `PUT`/`DELETE` BYOK vault routes without rewriting them to `POST`.
 */
object LiveVoiceHttpTransportRegistry {
    private val lock = Any()
    private var provider: ((GoatCoreClient, String) -> LiveVoiceHttpTransport?)? = null

    fun registerProvider(factory: ((GoatCoreClient, String) -> LiveVoiceHttpTransport?)?): AutoCloseable {
        synchronized(lock) { provider = factory }
        return AutoCloseable {
            synchronized(lock) {
                if (provider === factory) provider = null
            }
        }
    }

    internal fun resolve(coreClient: GoatCoreClient, environmentId: String): LiveVoiceHttpTransport? =
        synchronized(lock) { provider }?.invoke(coreClient, environmentId)
}

/**
 * Host HTTP transport for Live Voice v2 control & BYOK endpoints.
 *
 * Uses [LiveVoiceHttpTransportRegistry] when a method-preserving Pen HTTP transport (`GET`, `POST`,
 * `PUT`, `DELETE`) is registered; otherwise routes `GET`/`POST` over [LiveViewHostRpc] and fails
 * closed with HTTP 501 (`transport_unavailable`) for `PUT`/`DELETE` rather than silently rewriting
 * them to `POST`.
 */
internal class HostLiveVoiceHttpTransport(
    private val hostRpc: LiveViewHostRpc?,
    private val environmentId: String,
    private val coreClient: GoatCoreClient? = null,
) : LiveVoiceHttpTransport {
    override suspend fun request(
        method: String,
        path: String,
        contentType: String?,
        body: ByteArray?,
    ): LiveVoiceHttpResponse {
        coreClient?.let { client ->
            LiveVoiceHttpTransportRegistry.resolve(client, environmentId)?.let { registered ->
                return registered.request(method, path, contentType, body)
            }
        }
        val rpc = hostRpc ?: return LiveVoiceHttpResponse(503, """{"error":"offline"}""".toByteArray())
        val upperMethod = method.uppercase()
        val result = when (upperMethod) {
            "GET" -> rpc.performDeviceHttpGet(environmentId, path)
            "POST" -> rpc.performDeviceHttpPost(environmentId, path, body?.toString(Charsets.UTF_8).orEmpty())
            else -> return LiveVoiceHttpResponse(
                status = 501,
                body = """{"code":"transport_unavailable","recoverable":false,"message":"Host HTTP tunnel does not support $upperMethod for $path."}""".toByteArray(),
                contentType = "application/json",
            )
        }
        return when (result) {
            is CoreValueResult.Success -> LiveVoiceHttpResponse(200, result.value.toByteArray(), "application/json")
            is CoreValueResult.Failure -> {
                val extractedStatus = HTTP_STATUS_REGEX.find(result.message)?.groupValues?.getOrNull(1)?.toIntOrNull()
                val status = extractedStatus ?: if (result.isUnavailable) 503 else 400
                LiveVoiceHttpResponse(
                    status = status,
                    body = result.message.toByteArray(),
                )
            }
        }
    }
}

internal fun resolveLiveVoiceV2Offer(byokProvider: LiveVoiceByokProvider): LiveV2Offer = when (byokProvider) {
    LiveVoiceByokProvider.GEMINI -> LiveV2Offer.GeminiPcm(
        format = LiveV2AudioFormat.PCM16,
        sampleRateHz = LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ,
    )
    LiveVoiceByokProvider.GROK -> LiveV2Offer.XaiPcm(
        format = LiveV2AudioFormat.PCM16,
        sampleRateHz = LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ,
    )
    else -> LiveV2Offer.LocalStt(
        format = LiveV2AudioFormat.PCM16,
        sampleRateHz = LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ,
    )
}

/**
 * Negotiates [preferred] against the host's advertised [capabilities.transports] so a default
 * `LocalStt` offer cleanly selects `gemini_pcm` or `xai_pcm` on hosts that only expose realtime
 * PCM transports, and fails closed (`null`) if no supported transport matches.
 */
internal fun negotiateLiveVoiceV2Offer(
    preferred: LiveV2Offer,
    capabilities: LiveV2Capabilities,
): LiveV2Offer? {
    val supported = capabilities.transports
    val preferredKind = when (preferred) {
        is LiveV2Offer.CodexWebrtc -> LiveV2Transport.CODEX_WEBRTC
        is LiveV2Offer.OpenaiWebrtc -> LiveV2Transport.OPENAI_WEBRTC
        is LiveV2Offer.GeminiPcm -> LiveV2Transport.GEMINI_PCM
        is LiveV2Offer.XaiPcm -> LiveV2Transport.XAI_PCM
        is LiveV2Offer.LocalStt -> LiveV2Transport.LOCAL_STT
    }
    if (preferredKind in supported) return preferred
    // WebRTC offers carry SDP and cannot be silently downgraded to PCM without caller intent.
    if (preferred is LiveV2Offer.CodexWebrtc || preferred is LiveV2Offer.OpenaiWebrtc) return null
    return when {
        LiveV2Transport.GEMINI_PCM in supported -> LiveV2Offer.GeminiPcm(
            format = LiveV2AudioFormat.PCM16,
            sampleRateHz = LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ,
        )
        LiveV2Transport.XAI_PCM in supported -> LiveV2Offer.XaiPcm(
            format = LiveV2AudioFormat.PCM16,
            sampleRateHz = LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ,
        )
        LiveV2Transport.LOCAL_STT in supported -> LiveV2Offer.LocalStt(
            format = LiveV2AudioFormat.PCM16,
            sampleRateHz = LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ,
        )
        else -> null
    }
}

/**
 * Production [LiveVoiceSessionController] backed by [LiveVoiceV2StateHolder], [LiveVoiceV2WireClient],
 * [VoiceWsTransport], [AndroidLiveVoiceAudioEngine], and [LiveVoiceV2ByokStore].
 */
internal class HostBackedLiveVoiceSessionController(
    internal val targetRef: String,
    internal val wireClient: LiveVoiceV2WireClient,
    internal val byokStore: LiveVoiceV2ByokStore,
    private val scope: CoroutineScope,
    internal val stateHolder: LiveVoiceV2StateHolder,
) : LiveVoiceSessionController {
    override val snapshot: StateFlow<LiveVoiceV2UiSnapshot> = stateHolder.state

    override fun start() {
        stateHolder.start(
            targetRef = targetRef,
            offer = resolveLiveVoiceV2Offer(byokStore.state.value.selectedProvider),
        )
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

/**
 * Observes only [LiveVoiceV2UiSnapshot.isActive] with [distinctUntilChanged] so 50 Hz `inputLevel`
 * updates never trigger recomposition of the surrounding thread composer section.
 */
@Composable
internal fun rememberLiveVoiceActive(controller: LiveVoiceSessionController?): Boolean {
    if (controller == null) return false
    val activeFlow = remember(controller) {
        controller.snapshot.map { it.isActive }.distinctUntilChanged()
    }
    return activeFlow.collectAsStateWithLifecycle(initialValue = controller.snapshot.value.isActive).value
}

/**
 * Pure visibility rule for the Thread Detail Live Voice entry (`P1-C10`), matching RN
 * `ThreadComposer.tsx:1086-1100` (`LivePrimaryAction`) and `GoatBotComposerBar.kt:460-467`:
 * replaces the Send action circle only when the composer draft is empty, no attachments are
 * pending, no run is actively streaming, dictation is not active, and a live controller exists.
 */
internal fun shouldShowThreadLiveVoiceTrigger(
    draftText: String,
    hasAttachments: Boolean,
    isStreaming: Boolean,
    dictationActive: Boolean,
    hasLiveVoice: Boolean,
): Boolean = hasLiveVoice &&
    draftText.isBlank() &&
    !hasAttachments &&
    !isStreaming &&
    !dictationActive

/**
 * Creates a remembered production [LiveVoiceSessionController] bound to Thread Detail's
 * `(environmentId, rawThreadId)` target (`thread:<id>`), observing Android lifecycle `ON_STOP`
 * audio teardown and disposing cleanly on leave (`P1-C10`).
 */
@Composable
internal fun rememberThreadLiveVoiceController(
    coreClient: GoatCoreClient,
    environmentId: String?,
    threadId: String?,
): LiveVoiceSessionController? {
    val env = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    val rawTid = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let {
        HostScopedThreadId.parse(it, env).threadId.trim()
    }?.takeIf { it.isNotEmpty() } ?: return null
    val appContext = LocalContext.current.applicationContext
    val scope: CoroutineScope = rememberCoroutineScope()
    val lifecycleOwner = LocalLifecycleOwner.current
    val targetRef = remember(rawTid) {
        buildLiveV2TargetRef(threadId = rawTid, botId = null) ?: "thread:$rawTid"
    }
    val controller = remember(coreClient, env, targetRef, appContext, scope) {
        val byokStore = runCatching { LiveVoiceV2ByokStore.open(appContext) }
            .getOrElse { LiveVoiceV2ByokStore(InMemoryLiveVoiceSecretStore()) }
        val wireClient = LiveVoiceV2WireClient(
            http = HostLiveVoiceHttpTransport(coreClient as? LiveViewHostRpc, env, coreClient),
            webSocket = HostVoiceWsTransport(coreClient = coreClient, environmentId = env),
        )
        val audioEngine = AndroidLiveVoiceAudioEngine(appContext)
        val holder = LiveVoiceV2StateHolder(
            wireClient = wireClient,
            byokStore = byokStore,
            audioBridge = audioEngine,
            scope = scope,
        )
        HostBackedLiveVoiceSessionController(targetRef, wireClient, byokStore, scope, holder)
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

/**
 * Empty-draft Thread Detail Live Voice trigger button (`P1-C10`), matching RN
 * `LivePrimaryAction.tsx` and `GoatBotLiveVoiceTriggerButton` with Recessed Precision
 * tactile monochrome (`PHIL-03`) 48dp touch-target geometry.
 */
@Composable
internal fun ThreadLiveVoiceTriggerButton(
    enabled: Boolean,
    isActive: Boolean = false,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val label = if (isActive) "Open live voice" else "Start live voice"
    val interactive = enabled || isActive
    val fill = if (interactive) colors.primary else colors.foregroundMuted
    Box(
        modifier = modifier
            .sizeIn(
                minWidth = GoatLayout.MinTouchTarget,
                minHeight = GoatLayout.MinTouchTarget,
            )
            .clip(CircleShape)
            .alpha(if (interactive) 1f else 0.5f)
            .semantics { contentDescription = label }
            .clickable(
                enabled = interactive,
                role = Role.Button,
                onClickLabel = label,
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

/**
 * Thread Detail Live Voice v2 overlay card anchored above the thread composer (`P1-C10`),
 * aligned with RN `GlobalVoiceInputControl.tsx:42` and Bot Chat's `GoatBotLiveVoiceOverlayCard`.
 */
@Composable
internal fun ThreadLiveVoiceOverlayCard(
    controller: LiveVoiceSessionController,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val snap by controller.snapshot.collectAsStateWithLifecycle()
    val closeAndDismiss: () -> Unit = {
        controller.stop()
        onDismiss()
    }
    Box(modifier = modifier.padding(horizontal = GoatLayout.ComposerScreenInset, vertical = 6.dp)) {
        LiveVoiceV2Overlay(
            snapshot = snap,
            onStart = controller::start,
            onStop = closeAndDismiss,
            onToggleMute = controller::toggleMute,
            onBargeIn = controller::bargeIn,
            onRetry = controller::retry,
            onSelectByokProvider = controller::selectByokProvider,
            onSaveByokKey = controller::saveByokKey,
            onRemoveByokKey = controller::removeByokKey,
            onDismiss = closeAndDismiss,
        )
    }
}
