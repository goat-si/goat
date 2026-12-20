package si.goat.mobile.features.liveview

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Internal live-view RPC seam implemented by [LiveGoatCoreClient] and forwarded by
 * [CutoverGatedGoatCoreClient], allowing Wave 11F `RemoteBrowserSource` and `DevicePreviewSource`
 * to dispatch canonical `live_view_*`, `device_settings`, and `subscribe_preview_frames` frames.
 */
internal interface LiveViewHostRpc {
    val liveViewDispatcher: CoroutineDispatcher get() = Dispatchers.IO
    suspend fun performLiveViewRpc(
        environmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
    ): CoreValueResult<String>

    fun subscribeLiveViewTopic(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
    ): Boolean = subscribeLiveViewTopicWithId(scopeId, environmentId, topic, params) != null

    /** Subscribes via Rust `HostRpcClientHandle.subscribe` and returns the Rust-assigned `subId`. */
    fun subscribeLiveViewTopicWithId(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
    ): String? = null

    fun unsubscribeLiveViewTopic(
        environmentId: String?,
        subId: String,
    )

    fun registerPreviewFrameListener(
        subId: String,
        listener: (JSONObject) -> Unit,
    ): AutoCloseable = AutoCloseable {}

    fun registerLiveViewControlListener(
        threadId: String,
        listener: (JSONObject) -> Unit,
    ): AutoCloseable = AutoCloseable {}

    fun registerBoardUpdateListener(
        listener: (JSONObject) -> Unit,
    ): AutoCloseable = AutoCloseable {}

    fun registerBrowserTabOwnerListener(
        listener: (environmentId: String, root: JSONObject) -> Unit,
    ): AutoCloseable = AutoCloseable {}

    fun registerComputerUseStateListener(
        listener: (environmentId: String, root: JSONObject) -> Unit,
    ): AutoCloseable = AutoCloseable {}

    /** Pen HTTP `/api/device/` GET for phone-accessible device preview routes. */
    suspend fun performDeviceHttpGet(
        environmentId: String?,
        path: String,
    ): CoreValueResult<String> = CoreValueResult.Failure("Device preview HTTP is unavailable.", isUnavailable = true)

    /** Pen HTTP `/api/device/` POST for phone-accessible device preview routes. */
    suspend fun performDeviceHttpPost(
        environmentId: String?,
        path: String,
        bodyJson: String,
    ): CoreValueResult<String> = CoreValueResult.Failure("Device preview HTTP is unavailable.", isUnavailable = true)

    /** Pen HTTP `/api/device/` binary screenshot GET returning raw bytes + MIME type. */
    suspend fun fetchDeviceHttpBytes(
        environmentId: String?,
        path: String,
    ): CoreValueResult<Pair<ByteArray, String>> =
        CoreValueResult.Failure("Device preview HTTP is unavailable.", isUnavailable = true)
}
