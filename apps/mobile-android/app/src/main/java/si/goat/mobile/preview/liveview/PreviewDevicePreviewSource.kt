package si.goat.mobile.preview.liveview

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatus
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatusEntry
import si.goat.mobile.features.liveview.devicepreview.DeviceHostSummary
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DeviceOrientation
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersion
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersions

/**
 * In-memory [DevicePreviewSource] for Preview mode. Serves one Android emulator (`goat-dev` on host `lidge`)
 * bound to [PREVIEW_WAVE11F_THREAD_ID] (`thread-m3b`) with consistent host tool metadata and generated phone frames.
 */
internal class PreviewDevicePreviewSource : DevicePreviewSource {

    private data class StreamTrigger(
        val selectedKey: DevicePreviewKey?,
        val generation: Long,
        val mounted: Boolean,
    )

    private val lock = Any()
    private val observerScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private val connectedViewModels = LinkedHashSet<DevicePreviewViewModel>()
    private var interactionCount = 0
    private var lastStatusNote = "Interactive preview ready"

    private val initialDevice = DevicePreview(
        hostId = PREVIEW_DEVICE_HOST_ID,
        deviceId = DEMO_EMULATOR_ID,
        threadId = PREVIEW_WAVE11F_THREAD_ID,
        platform = DevicePlatform.ANDROID,
        physical = false,
        name = DEMO_EMULATOR_NAME,
        version = DEMO_EMULATOR_VERSION,
        hostLabel = PREVIEW_DEVICE_HOST_ID,
        hasDeviceRecord = true,
    )

    private val _devices = MutableStateFlow<List<DevicePreview>?>(listOf(initialDevice))
    override val devices: StateFlow<List<DevicePreview>?> = _devices.asStateFlow()

    private val _loadError = MutableStateFlow<Wave11FText?>(null)
    override val loadError: StateFlow<Wave11FText?> = _loadError.asStateFlow()

    private val _hostState = MutableStateFlow(buildReadyHostState())
    override val hostState: StateFlow<DevicePreviewHostState> = _hostState.asStateFlow()

    override val client: DevicePreviewClient = object : DevicePreviewClient {
        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            val frame = synchronized(lock) {
                interactionCount += 1
                lastStatusNote = describeInput(input, interactionCount)
                renderPhoneFrameLocked()
            }
            pushFrameToViewModels(key, frame)
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            _devices.update { current ->
                current?.filterNot { it.key == key }
            }
        }

        override suspend fun removeFromThread(key: DevicePreviewKey, threadId: String): Boolean {
            shutdown(key)
            return true
        }

        override suspend fun retryHost(hostId: String) {
            _hostState.update { state ->
                val updatedHosts = if (state.hosts.any { it.id == hostId }) {
                    state.hosts
                } else {
                    state.hosts + DeviceHostSummary(id = hostId, label = hostId, tools = defaultToolVersions())
                }
                state.copy(
                    hosts = updatedHosts,
                    hostStatuses = state.hostStatuses + (hostId to DeviceHostStatusEntry(DeviceHostStatus.READY)),
                )
            }
        }

        override suspend fun inspectDeviceTools() {
            _hostState.update { state ->
                val inspectedHosts = state.hosts.map { host ->
                    host.copy(tools = host.tools ?: defaultToolVersions(), toolInspectionError = null)
                }
                state.copy(hosts = inspectedHosts)
            }
        }
    }

    override fun retryLoad() {
        _loadError.value = null
    }

    override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
        if (threadId != PREVIEW_WAVE11F_THREAD_ID) {
            return AutoCloseable {}
        }

        // Seed devices/hostState if connect() is called before the destination's LaunchedEffect runs.
        val currentDevices = _devices.value
        if (viewModel.uiState.value.previews.isEmpty() && currentDevices != null) {
            viewModel.setDevices(currentDevices)
            viewModel.setHostState(_hostState.value)
        }
        viewModel.onScreenSize(PreviewDemoFrames.PHONE_WIDTH, PreviewDemoFrames.PHONE_HEIGHT)
        viewModel.onOrientation(DeviceOrientation.PORTRAIT)

        synchronized(lock) { connectedViewModels.add(viewModel) }

        val initialFrame = synchronized(lock) { renderPhoneFrameLocked() }
        deliverFrameIfMounted(viewModel, initialFrame)

        // Re-deliver whenever DevicePreviewDestination sets devices, reloads, or regains focus.
        val streamObserver = observerScope.launch {
            viewModel.uiState
                .map { StreamTrigger(it.selectedKey, it.streamGeneration, it.isStreamMounted) }
                .distinctUntilChanged()
                .collect { trigger ->
                    if (trigger.mounted && trigger.selectedKey != null && viewModel.uiState.value.frame == null) {
                        val bytes = synchronized(lock) { renderPhoneFrameLocked() }
                        viewModel.onFrame(
                            key = trigger.selectedKey,
                            generation = trigger.generation,
                            bytes = bytes,
                            width = PreviewDemoFrames.PHONE_WIDTH,
                            height = PreviewDemoFrames.PHONE_HEIGHT,
                        )
                    }
                }
        }

        return AutoCloseable {
            streamObserver.cancel()
            synchronized(lock) { connectedViewModels.remove(viewModel) }
        }
    }

    private fun deliverFrameIfMounted(viewModel: DevicePreviewViewModel, bytes: ByteArray) {
        val state = viewModel.uiState.value
        if (state.isStreamMounted && state.selectedKey != null) {
            viewModel.onFrame(
                key = state.selectedKey,
                generation = state.streamGeneration,
                bytes = bytes,
                width = PreviewDemoFrames.PHONE_WIDTH,
                height = PreviewDemoFrames.PHONE_HEIGHT,
            )
        }
    }

    private fun pushFrameToViewModels(key: DevicePreviewKey, bytes: ByteArray) {
        val snapshot = synchronized(lock) { connectedViewModels.toList() }
        snapshot.forEach { vm ->
            val state = vm.uiState.value
            if (state.isStreamMounted && state.selectedKey == key) {
                vm.onFrame(
                    key = key,
                    generation = state.streamGeneration,
                    bytes = bytes,
                    width = PreviewDemoFrames.PHONE_WIDTH,
                    height = PreviewDemoFrames.PHONE_HEIGHT,
                )
            }
        }
    }

    private fun renderPhoneFrameLocked(): ByteArray = PreviewDemoFrames.renderDevicePhoneJpeg(
        deviceName = DEMO_EMULATOR_NAME,
        hostLabel = PREVIEW_DEVICE_HOST_ID,
        statusNote = lastStatusNote,
    )

    private fun describeInput(input: DeviceInput, count: Int): String = when (input) {
        is DeviceInput.Button -> "Button ${input.button.name.lowercase()} · #$count"
        is DeviceInput.Tap -> "Tap · #$count"
        is DeviceInput.Touch -> "Touch ${input.phase.name.lowercase()} · #$count"
        is DeviceInput.Swipe -> "Swipe · #$count"
    }

    private fun buildReadyHostState(): DevicePreviewHostState = DevicePreviewHostState(
        supportsHostRetry = true,
        supportsToolInspection = true,
        hosts = listOf(
            DeviceHostSummary(
                id = PREVIEW_DEVICE_HOST_ID,
                label = PREVIEW_DEVICE_HOST_ID,
                tools = defaultToolVersions(),
            ),
        ),
        hostStatuses = mapOf(
            PREVIEW_DEVICE_HOST_ID to DeviceHostStatusEntry(
                status = DeviceHostStatus.READY,
                detail = null,
            ),
        ),
    )

    private fun defaultToolVersions(): DeviceToolVersions = DeviceToolVersions(
        hub = DeviceToolVersion(
            requiredVersion = "0.1.0",
            installedVersions = listOf("0.1.0"),
            runningVersion = "0.1.0",
        ),
        agent = DeviceToolVersion(
            requiredVersion = "0.1.0",
            installedVersions = listOf("0.1.0"),
            runningVersion = "0.1.0",
        ),
    )

    internal companion object {
        const val DEMO_EMULATOR_ID = "emulator-5554"
        const val DEMO_EMULATOR_NAME = "goat-dev"
        const val DEMO_EMULATOR_VERSION = "Android 15"
    }
}
