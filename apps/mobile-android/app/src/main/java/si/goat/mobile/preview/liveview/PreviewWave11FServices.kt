package si.goat.mobile.preview.liveview

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.threads.find.HistorySearchClient
import si.goat.mobile.features.liveview.remotebrowser.AutomationActivity
import si.goat.mobile.features.liveview.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.liveview.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FShowcase
import si.goat.mobile.features.liveview.overlay.Wave11FThreadServices

internal const val PREVIEW_WAVE11F_THREAD_ID = "thread-m3b"
internal const val PREVIEW_CHILD_THREAD_ID = "thread-m3b-qa"
internal const val PREVIEW_DEVICE_HOST_ID = "lidge"

/**
 * Deterministic, process-local Wave 11F services for the demo (`PreviewGoatCoreClient`) app.
 * Only [PREVIEW_WAVE11F_THREAD_ID] (`thread-m3b`) carries demo data; all other threads receive
 * empty flows and a null board so their Wave 11F surfaces remain hidden.
 */
fun previewWave11FServices(): Wave11FServices {
    val demoAutomationFeed = MutableStateFlow(initialDemoAutomationFeed())
    val remoteBrowserSource = PreviewRemoteBrowserSource(
        onEmergencyStopThread = { threadId ->
            if (threadId == PREVIEW_WAVE11F_THREAD_ID) {
                demoAutomationFeed.value = emptyList()
            }
        },
    )
    val devicePreviewSource = PreviewDevicePreviewSource()
    val threadServices = PreviewWave11FThreadServices(
        demoBrowserTabs = remoteBrowserSource.demoThreadTabs,
        demoAutomationFeed = demoAutomationFeed,
        demoBoardBinding = PreviewThreadBoardBinding(),
        historySearch = PreviewHistorySearchClient(),
        showcaseTranscriber = PreviewVoiceTranscriber(),
    )
    return Wave11FServices(
        remoteBrowserSource = remoteBrowserSource,
        devicePreviewSource = devicePreviewSource,
        thread = threadServices,
    )
}

private class PreviewWave11FThreadServices(
    private val demoBrowserTabs: StateFlow<List<Wave11FBrowserTab>>,
    private val demoAutomationFeed: MutableStateFlow<List<AutomationFeedEntry>>,
    demoBoardBinding: Wave11FBoardBinding,
    override val historySearch: HistorySearchClient,
    private val showcaseTranscriber: VoiceTranscriber,
) : Wave11FThreadServices {

    /**
     * N13-201: RN's interactive preview demo offers no dictation on Android; only the showcase capture does
     * (VoiceInputProvider.tsx:51-56). The demo transcriber is served only under [Wave11FShowcase.dictation].
     */
    override val voiceTranscriber: VoiceTranscriber?
        get() = if (Wave11FShowcase.dictation) showcaseTranscriber else null

    private val emptyTabs = MutableStateFlow<List<Wave11FBrowserTab>>(emptyList()).asStateFlow()
    private val emptyFeed = MutableStateFlow<List<AutomationFeedEntry>>(emptyList()).asStateFlow()
    private val nullBoard = MutableStateFlow<Wave11FBoardBinding?>(null).asStateFlow()
    private val demoBoard = MutableStateFlow<Wave11FBoardBinding?>(demoBoardBinding).asStateFlow()

    override val computerUseStop: ComputerUseStopClient = ComputerUseStopClient { _, _, threadId, _ ->
        // Local AutomationStripViewModel passes threadId = null (host-wide local stop); direct callers may pass thread-m3b.
        if (threadId == null || threadId == PREVIEW_WAVE11F_THREAD_ID) {
            demoAutomationFeed.value = emptyList()
        }
    }

    override fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>> =
        if (threadId == PREVIEW_WAVE11F_THREAD_ID) demoBrowserTabs else emptyTabs

    override fun automationFeed(environmentId: String, threadId: String): StateFlow<List<AutomationFeedEntry>> =
        if (threadId == PREVIEW_WAVE11F_THREAD_ID) demoAutomationFeed.asStateFlow() else emptyFeed

    override fun board(environmentId: String, threadId: String): StateFlow<Wave11FBoardBinding?> =
        if (threadId == PREVIEW_WAVE11F_THREAD_ID) demoBoard else nullBoard
}

private fun initialDemoAutomationFeed(): List<AutomationFeedEntry> = listOf(
    AutomationFeedEntry(
        activities = listOf(
            AutomationActivity(
                status = "running",
                computerUse = true,
                target = "Safari",
                sourceThreadId = PREVIEW_WAVE11F_THREAD_ID,
                threadId = PREVIEW_WAVE11F_THREAD_ID,
            ),
        ),
    ),
)
