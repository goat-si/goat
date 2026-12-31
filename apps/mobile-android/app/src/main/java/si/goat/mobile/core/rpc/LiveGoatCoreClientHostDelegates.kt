package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.push.LiveFcmPushController
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.push.PushRegistrationState
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.LiveBotRoster
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import java.util.concurrent.ConcurrentHashMap

/**
 * Bounded in-memory LRU cache for locally sent attachments (24 entries / 32 MiB cap) with
 * logical-to-transport environment aliasing for fleet-relayed threads.
 */
internal class LiveOptimisticAttachmentCache(
    private val runtime: LiveGoatCoreClientRuntime,
) {
    private val lock = Any()
    private val cache = LinkedHashMap<String, HostMediaPayload>(16, 0.75f, true)
    private var totalBytes: Long = 0L
    private val attachmentThreadByEnvKey = ConcurrentHashMap<String, String>()

    fun recordThread(envId: String, threadId: String, attachmentId: String) {
        val env = envId.trim()
        val tid = HostScopedThreadId.parse(threadId, env).threadId.trim()
        val aid = attachmentId.trim()
        if (env.isNotEmpty() && tid.isNotEmpty() && aid.isNotEmpty()) {
            attachmentThreadByEnvKey["$env::$aid"] = tid
        }
    }

    fun cache(
        envId: String,
        threadId: String,
        attachmentId: String,
        name: String,
        mimeType: String,
        bytes: ByteArray,
    ) {
        recordThread(envId, threadId, attachmentId)
        if (bytes.isEmpty() || bytes.size.toLong() > MAX_ENTRY_BYTES) return
        val key = "${envId.trim()}::${attachmentId.trim()}"
        val payload = HostMediaPayload(
            name = name.ifBlank { attachmentId },
            mimeType = mimeType.ifBlank { "application/octet-stream" },
            bytes = bytes.copyOf(),
            sourceUrl = "local://optimistic/$attachmentId",
        )
        synchronized(lock) {
            cache.remove(key)?.let { prev -> totalBytes -= prev.bytes.size.toLong() }
            cache[key] = payload
            totalBytes += payload.bytes.size.toLong()
            val iter = cache.entries.iterator()
            while (iter.hasNext() && (cache.size > MAX_ENTRIES || totalBytes > MAX_TOTAL_BYTES)) {
                val eldest = iter.next()
                if (eldest.key == key) break
                totalBytes -= eldest.value.bytes.size.toLong()
                iter.remove()
            }
        }
    }

    fun aliasForLogicalEnv(
        logicalEnvId: String,
        transportEnvId: String,
        rawThreadId: String,
        attachmentId: String,
    ) {
        recordThread(logicalEnvId, rawThreadId, attachmentId)
        if (logicalEnvId == transportEnvId) return
        val srcKey = "${transportEnvId.trim()}::${attachmentId.trim()}"
        val dstKey = "${logicalEnvId.trim()}::${attachmentId.trim()}"
        synchronized(lock) {
            val payload = cache[srcKey] ?: return
            cache[dstKey] = payload
        }
    }

    fun lookup(envId: String, attachmentId: String): HostMediaPayload? {
        val cleanId = attachmentId.trim()
        val directKey = "${envId.trim()}::$cleanId"
        val transportEnv = runtime.resolveRouteTarget(envId)?.transportEnvironmentId
        synchronized(lock) {
            cache[directKey]?.let { return it }
            if (!transportEnv.isNullOrBlank() && transportEnv != envId) {
                cache["${transportEnv.trim()}::$cleanId"]?.let { return it }
            }
        }
        return null
    }

    fun resolveThreadId(environmentId: String, threadId: String?, attachmentId: String): String? =
        threadId?.takeIf { it.isNotBlank() }
            ?: attachmentThreadByEnvKey["${environmentId.trim()}::${attachmentId.trim()}"]
            ?: runtime.resolveRouteTarget(environmentId)?.transportEnvironmentId?.let {
                attachmentThreadByEnvKey["${it.trim()}::${attachmentId.trim()}"]
            }

    companion object {
        private const val MAX_ENTRIES: Int = 24
        private const val MAX_ENTRY_BYTES: Long = 16L * 1024L * 1024L
        private const val MAX_TOTAL_BYTES: Long = 32L * 1024L * 1024L
    }
}

/** The [CoreValueResult.Failure.errorCode] of a device request this version of the host has no route for. */
internal const val DEVICE_ROUTE_MISSING = "device_route_missing"

/**
 * Carries the status and JSON body of a refused `/api/account/` request through [CoreValueResult.Failure], whose
 * message keeps only the HTTP status. The body can name the account, so callers must not log a failure's error code.
 */
internal object HostHttpErrorBody {
    private const val PREFIX = "http_body:"

    fun encode(path: String, status: Int, body: String): String? =
        if ((path.startsWith("/api/account/") || path.startsWith("/api/connectors/")) && body.trimStart().startsWith("{")) "$PREFIX$status:$body" else null

    fun decode(failure: CoreValueResult.Failure): Pair<Int, String>? {
        val rest = failure.errorCode?.takeIf { it.startsWith(PREFIX) }?.removePrefix(PREFIX) ?: return null
        val status = rest.substringBefore(':').toIntOrNull() ?: return null
        return status to rest.substringAfter(':')
    }
}

/**
 * Pure Kotlin [LiveViewHostRpc] implementation for [LiveGoatCoreClient] with deduplicated Pen HTTP
 * status mapping for device preview GET/POST requests.
 */
internal class LiveGoatCoreClientLiveViewRpc(
    private val runtime: LiveGoatCoreClientRuntime,
    private val penHttp: LivePenHttp,
) : LiveViewHostRpc {
    override val liveViewDispatcher: CoroutineDispatcher get() = runtime.ioDispatcher

    override suspend fun performLiveViewRpc(
        environmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
    ): CoreValueResult<String> = runtime.performCanonicalRpc(environmentId, method, params, clientRequestId)

    override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): Boolean =
        runtime.subscribeOnHost(scopeId, environmentId, topic, params)

    override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? =
        runtime.subscribeOnHostWithId(scopeId, environmentId, topic, params)

    override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) =
        runtime.unsubscribeOnHost(environmentId, subId)

    override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable {
        val carrier = runtime.rpcCoordinator.carrierOf(subId)
        val handle = runtime.frames.registerPreviewFrameListener(subId, carrier?.first, listener)
        // The socket can go after the request and before the listener is there to hear of it.
        if (carrier != null && runtime.attachedSockets[carrier.first]?.socketId != carrier.second) {
            runtime.frames.notifyPreviewEnvironmentDisconnected(carrier.first)
        }
        return handle
    }

    override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerLiveViewControlListener(threadId, listener)

    override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerBoardUpdateListener(listener)

    override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerBrowserTabOwnerListener(listener)

    override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerComputerUseStateListener(listener)

    private suspend inline fun performDeviceHttp(
        environmentId: String?,
        path: String,
        call: (envId: String) -> Pair<Int, String>,
    ): CoreValueResult<String> {
        val envId = runtime.resolveAttachedSocket(environmentId)?.environmentId
            ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        return try {
            val (status, body) = call(envId)
            when (status) {
                in 200..299 -> CoreValueResult.Success(body)
                404, 405, 501 -> CoreValueResult.Failure(
                    "This paired host does not expose device previews over the phone tunnel yet (HTTP $status).",
                    isUnavailable = true,
                    errorCode = HostHttpErrorBody.encode(path, status, body) ?: DEVICE_ROUTE_MISSING,
                )
                else -> CoreValueResult.Failure(
                    "Device request failed (HTTP $status).",
                    errorCode = HostHttpErrorBody.encode(path, status, body),
                )
            }
        } catch (t: Throwable) {
            CoreValueResult.Failure(t.message ?: "Device request failed.", isUnavailable = true)
        }
    }

    override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> =
        performDeviceHttp(environmentId, path) { envId -> penHttp.get(envId, path) }

    override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> =
        performDeviceHttp(environmentId, path) { envId -> penHttp.post(envId, path, "application/json", bodyJson.toByteArray(Charsets.UTF_8)) }

    override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> {
        val envId = runtime.resolveAttachedSocket(environmentId)?.environmentId
            ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        return try {
            CoreValueResult.Success(penHttp.fetchBytes(envId, path))
        } catch (t: Throwable) {
            CoreValueResult.Failure(t.message ?: "Device preview screenshot failed.", isUnavailable = true)
        }
    }
}

/**
 * Pure compile-time Kotlin delegation bundle (`MIG-01`, ZERO reflection / R8-safe) for
 * [GoatBotRosterClient], [ThreadExtendedActionsClient], [PushRegistrationClient], and [LiveViewHostRpc].
 */
internal class LiveGoatCoreClientHostDelegates :
    GoatBotRosterClient,
    ThreadExtendedActionsClient,
    PushRegistrationClient,
    LiveViewHostRpc {

    lateinit var roster: LiveBotRoster
    lateinit var actions: LiveGoatCoreClientActions
    lateinit var push: LiveFcmPushController
    lateinit var liveView: LiveGoatCoreClientLiveViewRpc

    // GoatBotRosterClient
    override val botRoster get() = roster.botRoster
    override fun selectBotRosterMachine(id: String?) = roster.selectBotRosterMachine(id)
    override fun botCreationAvailability(id: String) = roster.botCreationAvailability(id)
    override fun botCreationCapabilities(environmentId: String) = roster.botCreationCapabilities(environmentId)
    override fun botCreationModels(environmentId: String) = roster.botCreationModels(environmentId)
    override suspend fun retryBotRoster() = roster.retryBotRoster()
    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) =
        roster.createBot(environmentId, name, purpose, avatar, requestId)
    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String) =
        roster.createBotWithProfile(environmentId, profile, requestId)
    override suspend fun botAvatarImage(environmentId: String, url: String) = roster.botAvatarImage(environmentId, url)
    override suspend fun generateBotAvatar(environmentId: String, prompt: String) = roster.generateBotAvatar(environmentId, prompt)
    override suspend fun uploadBotAvatar(environmentId: String, bytes: ByteArray, mimeType: String) =
        roster.uploadBotAvatar(environmentId, bytes, mimeType)

    // ThreadExtendedActionsClient
    override suspend fun clearThreadSession(threadId: String) = actions.clearThreadSession(threadId)
    override suspend fun createSideChat(threadId: String, prompt: String?) = actions.createSideChat(threadId, prompt)
    override suspend fun resumableSideChat(threadId: String) = actions.sideChats.resumable(threadId)
    override fun sideChats(threadId: String) = actions.sideChats.shown(threadId)
    override fun noteOpenedSideChat(threadId: String, sideChatId: String) = actions.sideChats.opened(threadId, sideChatId)
    override suspend fun rewindThreadBranch(threadId: String, targetRunId: String, newText: String?, clientRequestId: String?) =
        actions.rewindThreadBranch(threadId, targetRunId, newText, clientRequestId)
    override suspend fun switchThreadBranch(threadId: String, targetRunId: String) = actions.switchThreadBranch(threadId, targetRunId)
    override suspend fun preCompactForkThread(threadId: String) = actions.preCompactForkThread(threadId)
    override suspend fun sendChatApproval(threadId: String, text: String, binding: ChatApprovalBinding) =
        actions.sendChatApproval(threadId, text, binding)
    override suspend fun stopStalledWork(workerThreadId: String, runId: String, lastActivityAt: String) =
        actions.stopStalledWork(workerThreadId, runId, lastActivityAt)
    override suspend fun waitOnStalledWork(workerThreadId: String, runId: String, lastActivityAt: String) =
        actions.waitOnStalledWork(workerThreadId, runId, lastActivityAt)
    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String) =
        actions.editQueuedInput(threadId, inputId, text)
    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>) =
        actions.reorderQueuedInputs(threadId, inputIds)
    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) =
        actions.promoteQueuedToSteer(threadId, inputId)

    // PushRegistrationClient
    override val pushRegistrationState: StateFlow<PushRegistrationState> get() = push.pushRegistrationState
    override suspend fun registerFcmPushToken(token: String, environmentId: String?) = push.registerFcmPushToken(token, environmentId)
    override suspend fun unregisterFcmPushToken(environmentId: String?) = push.unregisterFcmPushToken(environmentId)

    // LiveViewHostRpc
    override val liveViewDispatcher: CoroutineDispatcher get() = liveView.liveViewDispatcher
    override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
        liveView.performLiveViewRpc(environmentId, method, params, clientRequestId)
    override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) =
        liveView.subscribeLiveViewTopic(scopeId, environmentId, topic, params)
    override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) =
        liveView.subscribeLiveViewTopicWithId(scopeId, environmentId, topic, params)
    override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) =
        liveView.unsubscribeLiveViewTopic(environmentId, subId)
    override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit) =
        liveView.registerPreviewFrameListener(subId, listener)
    override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit) =
        liveView.registerLiveViewControlListener(threadId, listener)
    override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit) =
        liveView.registerBoardUpdateListener(listener)
    override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit) =
        liveView.registerBrowserTabOwnerListener(listener)
    override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit) =
        liveView.registerComputerUseStateListener(listener)
    override suspend fun performDeviceHttpGet(environmentId: String?, path: String) =
        liveView.performDeviceHttpGet(environmentId, path)
    override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String) =
        liveView.performDeviceHttpPost(environmentId, path, bodyJson)
    override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) =
        liveView.fetchDeviceHttpBytes(environmentId, path)
}
