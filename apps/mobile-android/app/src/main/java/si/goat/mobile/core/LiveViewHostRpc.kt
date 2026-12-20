package si.goat.mobile.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import org.json.JSONObject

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
    ): Boolean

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
}
