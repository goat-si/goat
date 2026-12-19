package si.goat.mobile.features.devicepreview

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.StateFlow

/**
 * A host connection that carries device previews: the host's device list ([devices], null until it loads), input
 * and shutdown through [client], and frames pushed into the view model by [connect]. The workspace registers
 * `ThreadDevicePreview` only when it has one; the Android core client carries no device transport yet.
 */
interface DevicePreviewSource {
    val devices: StateFlow<List<DevicePreview>?>
    /** The device-list load failure to show with Retry, or null. */
    val loadError: StateFlow<String?>
    val client: DevicePreviewClient

    /** Retries loading the host's device list after a [loadError] (RN `state.refresh`). */
    fun retryLoad()

    /** Starts streaming the selected device's frames into [viewModel]; closing the handle stops the stream. */
    fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable
}

/**
 * RN `ThreadDevicePreview` (`DevicePreviewRouteScreen.tsx`). Like RN (lines 133-134), the route closes itself
 * once the loaded list has no preview for this thread; until it loads, the screen shows its spinner.
 */
@Composable
fun DevicePreviewDestination(
    threadId: String,
    source: DevicePreviewSource,
    initialDeviceKey: String? = null,
    onClose: () -> Unit,
) {
    val normalizedInitialKey = initialDeviceKey?.ifEmpty { null }
    val viewModel: DevicePreviewViewModel = viewModel(
        key = "device-preview:$threadId:${normalizedInitialKey.orEmpty()}",
    ) {
        DevicePreviewViewModel(
            client = source.client,
            threadId = threadId,
            initialDeviceKey = normalizedInitialKey,
        )
    }
    val devices by source.devices.collectAsState()
    val loadError by source.loadError.collectAsState()
    LaunchedEffect(viewModel, devices) {
        val loaded = devices ?: return@LaunchedEffect
        viewModel.setDevices(loaded)
        if (threadDevicePreviews(loaded, threadId).isEmpty()) onClose()
    }
    LaunchedEffect(viewModel, loadError) {
        viewModel.setLoadError(loadError)
    }
    DisposableEffect(source, threadId, viewModel) {
        val feed = source.connect(threadId, viewModel)
        onDispose { feed.close() }
    }
    DevicePreviewScreen(
        viewModel = viewModel,
        onClose = onClose,
        onRetryLoad = source::retryLoad,
    )
}
