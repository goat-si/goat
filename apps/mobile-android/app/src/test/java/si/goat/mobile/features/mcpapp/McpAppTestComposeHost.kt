package si.goat.mobile.features.mcpapp

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MonotonicFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.getAllSemanticsNodes
import kotlin.coroutines.resume
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.McpAppBridge
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.core.media.McpAppSession
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName

internal class ManualFrameClock : MonotonicFrameClock {
    private val waiters = ArrayDeque<Pair<(Long) -> Any?, CancellableContinuation<Any?>>>()
    private var frameTimeNanos: Long = 0L

    override suspend fun <R> withFrameNanos(onFrame: (frameTimeNanos: Long) -> R): R =
        suspendCancellableCoroutine { continuation ->
            @Suppress("UNCHECKED_CAST")
            val entry = (onFrame as (Long) -> Any?) to (continuation as CancellableContinuation<Any?>)
            waiters.addLast(entry)
            continuation.invokeOnCancellation { waiters.remove(entry) }
        }

    fun dispatchFrame(stepNanos: Long = 16_000_000L) {
        frameTimeNanos += stepNanos
        val count = waiters.size
        repeat(count) {
            val (onFrame, continuation) = waiters.removeFirst()
            if (continuation.isActive) {
                runCatching { onFrame(frameTimeNanos) }
                    .onSuccess { continuation.resume(it) }
                    .onFailure { continuation.cancel(it) }
            }
        }
    }
}

internal class McpAppTestComposeHost {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity: ComponentActivity get() = controller.get()
    private val frameClock = ManualFrameClock()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate + frameClock)
    private val recomposer = Recomposer(scope.coroutineContext)

    init {
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
    }

    fun setContent(content: @Composable () -> Unit) {
        val view = ComposeView(activity).apply {
            setParentCompositionContext(recomposer)
            setContent(content)
        }
        activity.setContentView(view)
    }

    @OptIn(ExperimentalComposeUiApi::class)
    fun pumpFrames(cycles: Int = 8) {
        val looper = shadowOf(Looper.getMainLooper())
        repeat(cycles) {
            Snapshot.sendApplyNotifications()
            looper.idle()
            frameClock.dispatchFrame()
            looper.idle()
            findComposeRoots(activity.window.decorView).forEach { it.measureAndLayoutForTest() }
        }
        Snapshot.sendApplyNotifications()
        looper.idle()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    fun collectSemanticsNodes(): List<SemanticsNode> {
        pumpFrames()
        return findComposeRoots(activity.window.decorView).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    fun findWebViews(): List<WebView> = findWebViewsIn(activity.window.decorView)

    fun dispose() {
        recomposer.cancel()
        scope.cancel()
        controller.pause().stop().destroy()
        // Run what the teardown posted before Robolectric resets the looper: a frame left scheduled on
        // Compose's process-wide main dispatcher would starve the next Compose class in this sandbox.
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun findWebViewsIn(view: View): List<WebView> = when (view) {
        is WebView -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findWebViewsIn(view.getChildAt(it)) }
        else -> emptyList()
    }
}

internal class RecordingMcpAppSession : McpAppSession {
    var closeCount: Int = 0
        private set
    val closeTraces = mutableListOf<String>()

    override fun receive(message: String, userActivated: Boolean) {}

    override fun close() {
        closeCount += 1
        closeTraces += Throwable("session.close #$closeCount").stackTraceToString().lines().take(12).joinToString(" | ")
    }
}

internal data class RecordedMcpAppOpenCall(
    val environmentId: String,
    val threadId: String,
    val conversationThreadId: String,
    val itemId: String,
    val bridge: McpAppBridge,
    val session: RecordingMcpAppSession,
)

internal class RecordingMcpAppHost(
    private val forkParentMap: Map<String, String> = emptyMap(),
) : GoatRichContentHost {
    val openCalls = mutableListOf<RecordedMcpAppOpenCall>()
    val conversationRequests = mutableListOf<Triple<String, String, String?>>()
    var document: McpAppDocument = McpAppDocument(
        server = "Linear",
        frameUrl = "https://127.0.0.1:43123/api/assets/tok/app.html",
        allow = "clipboard-write",
    )

    override fun conversationThreadFor(
        environmentId: String,
        threadId: String,
        requested: String?,
    ): String {
        conversationRequests += Triple(environmentId, threadId, requested)
        if (requested == null) return threadId
        var current: String? = requested
        repeat(64) {
            if (current == threadId) return requested
            current = forkParentMap[current]
        }
        return threadId
    }

    override suspend fun resolveMcpApp(
        environmentId: String,
        threadId: String,
        itemId: String,
        revision: String?,
    ): HostCallResult<McpAppDocument> = HostCallResult.Success(document)

    override suspend fun openMcpAppSession(
        environmentId: String,
        threadId: String,
        conversationThreadId: String,
        itemId: String,
        bridge: McpAppBridge,
    ): HostCallResult<McpAppSession> {
        val session = RecordingMcpAppSession()
        openCalls += RecordedMcpAppOpenCall(
            environmentId = environmentId,
            threadId = threadId,
            conversationThreadId = conversationThreadId,
            itemId = itemId,
            bridge = bridge,
            session = session,
        )
        return HostCallResult.Success(session)
    }
}

internal fun makeMcpAppTestNavigator(): GoatNavigator {
    val registry = GoatDestinationRegistry()
    GoatRouteName.entries.forEach { registry.register(it) { } }
    return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = { })
}
