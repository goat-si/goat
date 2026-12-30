package si.goat.mobile.features.liveview.devicepreview

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.navigation.GoatStackEntry

/**
 * A host connection that carries device previews: the host's device list ([devices], null until it loads),
 * [hostState] (host retry/tool inspection capabilities, tool versions, and host statuses), input/shutdown/host
 * commands through [client], and frames pushed into the view model by [connect]. The workspace registers
 * `ThreadDevicePreview` only when it has one; the Android core client carries no device transport yet.
 */
interface DevicePreviewSource {
    val devices: StateFlow<List<DevicePreview>?>
    /** The device-list load failure to show with Retry, or null. */
    val loadError: StateFlow<Wave11FText?>
    /** Host capabilities, tool inspection results, and per-host statuses (RN `DeviceServiceState`). */
    val hostState: StateFlow<DevicePreviewHostState>
    val client: DevicePreviewClient

    /** The same for the computer of [threadId] only. A source with a single computer has nothing to tell apart. */
    fun devicesOf(threadId: String): StateFlow<List<DevicePreview>?> = devices
    fun loadErrorOf(threadId: String): StateFlow<Wave11FText?> = loadError
    fun hostStateOf(threadId: String): StateFlow<DevicePreviewHostState> = hostState
    fun clientOf(threadId: String): DevicePreviewClient = client

    /** Keeps [devicesOf] current until the handle closes. */
    fun watchDevices(threadId: String): AutoCloseable = AutoCloseable {}

    /** Something happened that can open or close a device, so a watched list is read again at once. */
    fun refreshDevices(threadId: String) = Unit

    /** Retries loading the host's device list after a [loadError] (RN `state.refresh`). */
    fun retryLoad()

    /** Starts streaming the selected device's frames into [viewModel]; closing the handle stops the stream. */
    fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable
}

/**
 * RN `ThreadDevicePreview` (`DevicePreviewRouteScreen.tsx`). Like RN (lines 132-134), the route closes itself
 * once the loaded list has no preview for this thread only while focused; until it loads, the screen shows its spinner.
 */
@Composable
fun DevicePreviewDestination(
    threadId: String,
    source: DevicePreviewSource,
    initialDeviceKey: String? = null,
    isFocused: Boolean = true,
    onClose: () -> Unit,
) {
    val normalizedInitialKey = initialDeviceKey?.ifEmpty { null }
    val viewModel: DevicePreviewViewModel = viewModel(
        key = "device-preview:$threadId:${normalizedInitialKey.orEmpty()}",
    ) {
        DevicePreviewViewModel(
            client = source.clientOf(threadId),
            threadId = threadId,
            initialDeviceKey = normalizedInitialKey,
        )
    }
    val uiState by viewModel.uiState.collectAsStateWithLifecycle()
    val devices by remember(source, threadId) { source.devicesOf(threadId) }.collectAsStateWithLifecycle()
    val loadError by remember(source, threadId) { source.loadErrorOf(threadId) }.collectAsStateWithLifecycle()
    val hostState by remember(source, threadId) { source.hostStateOf(threadId) }.collectAsStateWithLifecycle()

    val lifecycleOwner = LocalLifecycleOwner.current
    var lifecycleFocused by remember(lifecycleOwner) {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, _ ->
            lifecycleFocused = lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        lifecycleFocused = lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    LaunchedEffect(viewModel, devices) {
        val loaded = devices ?: return@LaunchedEffect
        viewModel.setDevices(loaded)
    }
    LaunchedEffect(viewModel, loadError) {
        viewModel.setLoadError(loadError)
    }
    LaunchedEffect(viewModel, hostState) {
        viewModel.setHostState(hostState)
    }
    // RN DevicePreviewRouteScreen.tsx:132-134: auto-close on empty previews only while focused.
    val shouldClose = shouldAutoCloseDevicePreview(
        isFocused = isFocused && lifecycleFocused && uiState.isFocused,
        hasLoadedDevices = devices != null,
        threadPreviewCount = devices?.let { threadDevicePreviews(it, threadId).size } ?: 0,
    )
    LaunchedEffect(shouldClose, onClose) {
        if (shouldClose) onClose()
    }
    // RN DevicePreviewRouteScreen.tsx:309: key={`${preview.key}:${streamAttempt}`} remounts stream on reload.
    DisposableEffect(source, threadId, viewModel, uiState.reloadAttempt) {
        val feed = source.connect(threadId, viewModel)
        onDispose { feed.close() }
    }
    LifecycleStartEffect(source, threadId) {
        val watch = source.watchDevices(threadId)
        onStopOrDispose { watch.close() }
    }
    DevicePreviewScreen(
        viewModel = viewModel,
        onClose = onClose,
        onRetryLoad = source::retryLoad,
        isFocused = isFocused,
    )
}

/**
 * RN useIsFocused for a stack entry (DevicePreviewRouteScreen.tsx:105,132): the entry is focused only while it is the
 * top of the navigator's stack, so a sheet or page pushed over the preview unfocuses it. A null key (no navigator
 * entry, e.g. a preview) counts as focused.
 */
fun isGoatEntryOnTop(stack: List<GoatStackEntry>, entryKey: Long?): Boolean =
    entryKey == null || stack.lastOrNull()?.key == entryKey
