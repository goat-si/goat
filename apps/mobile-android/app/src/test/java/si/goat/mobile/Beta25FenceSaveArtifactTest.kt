package si.goat.mobile

import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RichFenceBlock
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/** Beta .25, RP-02: charts and live visuals written in a reply can be saved (hook of RichFenceBlock). */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta25FenceSaveArtifactTest {
    private var ui: Ui? = null

    @After
    fun tearDown() {
        ui?.close()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @Test
    fun aChartInAReplyCanBeSaved() {
        val host = Host()
        val shown = render(host) { RichFenceBlock(RichBlock.Fence(info = "chart-json", code = CHART, closed = true, sourceOffset = 0), streaming = false) }
        shown.click("Save as artifact")
        shown.await("the saved state") { shown.has("Open artifact") }
        assertEquals(listOf("chart_json" to CHART), host.created.map { it.kind to it.text })
    }

    @Test
    fun aLiveVisualInAReplyCanBeSaved() {
        val shown = render(Host()) { RichFenceBlock(RichBlock.Fence(info = "live-html", code = "<b>From a reply</b>", closed = true, sourceOffset = 0), streaming = false) }
        assertTrue(shown.has("Save as artifact"))
        val writing = render(Host()) { RichFenceBlock(RichBlock.Fence(info = "live-html", code = "<b>From a reply", closed = false, sourceOffset = 0), streaming = true) }
        assertFalse(writing.has("Save as artifact"))
    }

    private data class Created(val environmentId: String, val title: String, val kind: String, val text: String, val threadId: String?)

    /** A machine with one text artifact that refuses to overwrite a version it was not told about. */
    private class Host : GoatRichContentHost, ArtifactParityHost {
        val texts = mutableListOf<String>()
        val updates = mutableListOf<Pair<Int, String>>()
        val created = mutableListOf<Created>()
        var loseNextAnswer = false
        var refusal: String? = null

        fun save(text: String) { texts += text }
        fun record(id: String = "art_1", title: String = "Notes", kind: String = "markdown") = ArtifactRecord(
            artifactId = id, title = title, kind = kind, latestVersion = texts.size.coerceAtLeast(1), latestVersionId = "v${texts.size}", updatedAtMs = 1L, createdAtMs = 1L,
        )
        private fun version(n: Int) = ArtifactVersionRecord("art_1", n, "v$n", "sha$n", 1L, pinned = false, change = "edit", createdAtMs = n.toLong())

        override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
            HostCallResult.Success(ArtifactDetail(record(), texts.indices.reversed().map { version(it + 1) }))
        override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> =
            HostCallResult.Success(ArtifactText(record(), version(version), texts[version - 1]))

        override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String): HostCallResult<ArtifactWrite> {
            updates += expectedVersion to text
            if (expectedVersion != texts.size) return HostCallResult.Failure(HostCallError(code = "version_conflict"))
            save(text)
            if (loseNextAnswer) {
                loseNextAnswer = false
                return HostCallResult.Failure(HostCallError(code = "timeout"))
            }
            return HostCallResult.Success(ArtifactWrite(record(), version(texts.size), replayed = false))
        }

        override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?): HostCallResult<ArtifactWrite> {
            refusal?.let { return HostCallResult.Failure(HostCallError(code = "refused", message = it)) }
            created += Created(environmentId, title, kind, text, threadId)
            return HostCallResult.Success(ArtifactWrite(record("art_${created.size}", title, kind), version(1), replayed = false))
        }

        override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?): HostCallResult<ArtifactWrite> =
            error("not used")
        override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean): HostCallResult<ArtifactSavedToWorkspace> =
            error("not used")
    }

    private fun render(host: Host, canOperate: Boolean = true, threadId: String? = "thr-1", content: @Composable () -> Unit): Ui {
        ui?.close()
        val scope = RichContentScope(host = host, environmentId = "env-1", threadId = threadId, machineLabel = "Studio", canOperateHost = canOperate)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.ArtifactViewer) {} })
        return Ui {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) { ProvideRichContent(scope) { Column { content() } } }
        }.also { ui = it }
    }

    /** Own recomposer: the default one stays bound to the first Robolectric test (Beta21SettingsUsageWorktreesTest). */
    private class Ui(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val clock = BroadcastFrameClock()
        private val main = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + clock
        private val recomposer = Recomposer(main)
        private val job = CoroutineScope(main).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        private fun roots(): List<ViewRootForTest> = buildList {
            fun walk(v: android.view.View) {
                if (v is ViewRootForTest) add(v)
                if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            walk(view)
        }

        private fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

        private fun texts(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            frameNanos += 50_000_000L
            clock.sendFrame(frameNanos)
            roots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        fun has(text: String) = nodes().any { node -> texts(node).any { text in it } }

        fun await(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!ready()) {
                if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${nodes().flatMap(::texts)}")
                Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
                settle()
            }
        }

        fun click(label: String) {
            val node = nodes().last { node -> label in texts(node) && node.config.getOrNull(SemanticsActions.OnClick) != null }
            node.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }

        fun close() {
            view.disposeComposition()
            shadowOf(Looper.getMainLooper()).idle()
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
        }
    }

    private companion object {
        const val CHART = """{"type":"bar","labels":["reply","b"],"series":[{"name":"n","data":[1,2]}]}"""
    }
}
