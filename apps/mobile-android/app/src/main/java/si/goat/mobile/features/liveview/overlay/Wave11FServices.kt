package si.goat.mobile.features.liveview.overlay

import java.util.WeakHashMap
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.isLiveBacked
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.find.HistorySearchClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.liveview.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.threads.board.BoardRescueClient
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.preview.liveview.previewWave11FServices

/** A browser tab a thread's agent has open (RN `useThreadServerBrowserTabs`, `ThreadBrowserFloat.tsx:68-73`). */
data class Wave11FBrowserTab(
    val tabId: String,
    val machine: String? = null,
    val owner: RemoteBrowserTabOwner = RemoteBrowserTabOwner.AGENT,
    /** Only for a tab of an agent, and without what the host took out of the address. */
    val title: String? = null,
    val url: String? = null,
)

/** The Thread actions menu's Board subtitle counts (RN `lib/threadBoardEntry.ts:54-64`). */
data class Wave11FBoardSummary(val needsYou: Int = 0, val active: Int = 0)

/** One thread's board as the host serves it (RN `useBoardEntry`, `MobileBoardHost.tsx`). */
interface Wave11FBoardBinding {
    val boardId: String
    /** The viewer may operate the thread (RN `canOperateThread`). */
    val canWrite: Boolean
    val client: ThreadBoardClient
    val rescueClient: BoardRescueClient?
    val summary: StateFlow<Wave11FBoardSummary>
    /** Feeds snapshots and live-work context into [viewModel] until the handle closes. */
    fun connect(viewModel: ThreadBoardViewModel): AutoCloseable
}

/** Per-thread host data the thread screen's Wave 11F surfaces read. Each surface hides while its part is empty. */
interface Wave11FThreadServices {
    /** Browser tabs open for the thread; the floating browser card shows and the status pill counts them while non-empty. */
    fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>>
    /** The thread's automation feed (computer use); the status pill offers the emergency stop while it has an active entry. */
    fun automationFeed(environmentId: String, threadId: String): StateFlow<List<AutomationFeedEntry>>
    /** Stops computer use; null when the host does not offer Stop (RN `hostSupportsComputerUseStop`). */
    val computerUseStop: ComputerUseStopClient?
    /** The thread's board, or null while it has none available. */
    fun board(environmentId: String, threadId: String): StateFlow<Wave11FBoardBinding?>
    /** Host history search; null hides Search history. */
    val historySearch: HistorySearchClient?
    /** Speech to text; null hides dictation, as on RN Android (`native/voiceTranscription.ts:3-12`). */
    val voiceTranscriber: VoiceTranscriber?
}

/**
 * What the connected host can serve for the Wave 11F surfaces. A null part keeps its surface closed: the routes stay
 * unregistered and the thread screen shows no entry point. The demo (Preview) client and every live-backed client,
 * wrapped or not, serve them.
 */
class Wave11FServices(
    val remoteBrowserSource: RemoteBrowserSource? = null,
    val devicePreviewSource: DevicePreviewSource? = null,
    val thread: Wave11FThreadServices? = null,
) {
    companion object {
        val None = Wave11FServices()
    }
}

private val servicesByClient = WeakHashMap<GoatCoreClient, Wave11FServices>()

/**
 * The render and showcase harness switch (RN's showcase capture, VoiceInputProvider.tsx:51-56,
 * mobilePreviewDemo.ts:284-335). Only headless evidence and showcase tests set it; the app never does.
 */
object Wave11FShowcase {
    /** Lets the demo client offer dictation so the harness can draw the voice bar and the edge pill. */
    @Volatile
    var dictation: Boolean = false
}

/**
 * The transcriber the thread's dictation may use, or null to show no dictation entry.
 * - Live-backed clients (`LiveGoatCoreClient` behind any wrappers) expose the host WAV transcriber
 *   (`/api/voice/prewarm` + `/api/voice/transcribe`) when available.
 * - The interactive demo (`PreviewGoatCoreClient`) offers dictation only under the showcase switch.
 * - Unbound clients never offer dictation.
 */
fun wave11fDictationTranscriber(coreClient: GoatCoreClient, services: Wave11FServices): VoiceTranscriber? =
    when {
        coreClient is PreviewGoatCoreClient -> if (Wave11FShowcase.dictation) services.thread?.voiceTranscriber else null
        coreClient.isLiveBacked() -> services.thread?.voiceTranscriber
        else -> null
    }

/** The services for [coreClient], one instance per client so the shell and every thread screen share state. */
fun wave11fServicesFor(coreClient: GoatCoreClient): Wave11FServices = synchronized(servicesByClient) {
    servicesByClient.getOrPut(coreClient) {
        when {
            coreClient is PreviewGoatCoreClient -> previewWave11FServices()
            coreClient.isLiveBacked() -> liveWave11FServices(coreClient)
            else -> Wave11FServices.None
        }
    }
}
