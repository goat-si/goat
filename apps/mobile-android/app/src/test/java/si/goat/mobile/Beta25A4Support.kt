package si.goat.mobile

import android.content.Context
import android.content.res.Configuration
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
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.Duration
import java.util.Locale
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import si.goat.mobile.features.artifacts.ArtifactCacheEpochStore
import si.goat.mobile.features.artifacts.ArtifactDraftProblem
import si.goat.mobile.features.artifacts.ArtifactDrafts
import si.goat.mobile.features.artifacts.ArtifactInvalidationEvent
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.artifacts.ArtifactTextState
import si.goat.mobile.features.artifacts.ArtifactsController
import si.goat.mobile.features.artifacts.ResourcesArtifactStrings
import si.goat.mobile.features.artifacts.RustWave2ArtifactsAdapter
import si.goat.mobile.features.artifacts.SavableVisualCard
import si.goat.mobile.features.artifacts.SavableVisualKind
import si.goat.mobile.features.artifacts.SavedVisuals
import si.goat.mobile.features.artifacts.artifactTitleFor
import si.goat.mobile.features.artifacts.artifactVisualHtml
import si.goat.mobile.features.artifacts.canEditText
import si.goat.mobile.features.artifacts.createArtifactCache
import si.goat.mobile.features.artifacts.discardDraft
import si.goat.mobile.features.artifacts.keepDraftText
import si.goat.mobile.features.artifacts.leaveEdit
import si.goat.mobile.features.artifacts.resumeDraft
import si.goat.mobile.features.artifacts.saveDraft
import si.goat.mobile.features.artifacts.setDraftText
import si.goat.mobile.features.artifacts.standaloneVisualHtml
import si.goat.mobile.features.artifacts.startEdit
import si.goat.mobile.features.artifacts.useLatestText
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.terminal.TerminalStrings
import si.goat.mobile.features.devtools.terminal.openableLink
import si.goat.mobile.features.devtools.terminal.terminalLinkRoute
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.liveWave11FServices
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserKey
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserLiveAccess
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.code.HighlightedCodeBlock
import si.goat.mobile.features.richcontent.livehtml.createGoatVizThemePayload
import si.goat.mobile.features.richcontent.livehtml.mobileHtmlRenderTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.terminal.TerminalTap

@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
internal object Beta25A4Support {
    data class Created(val environmentId: String, val title: String, val kind: String, val text: String, val threadId: String?)

    /** A machine with one text artifact that refuses to overwrite a version it was not told about. */
    class Host : GoatRichContentHost, ArtifactParityHost {
        val texts = mutableListOf<String>()
        val updates = mutableListOf<Pair<Int, String>>()
        val created = mutableListOf<Created>()
        var loseNextAnswer = false
        var refusal: String? = null
        var updateFailure: String? = null

        fun save(text: String) { texts += text }
        fun record(id: String = "art_1", title: String = "Notes", kind: String = "markdown") = ArtifactRecord(
            artifactId = id, title = title, kind = kind, latestVersion = texts.size.coerceAtLeast(1), latestVersionId = "v${texts.size}", updatedAtMs = 1L, createdAtMs = 1L,
        )
        private fun version(n: Int) = ArtifactVersionRecord("art_1", n, "v$n", "sha$n", 1L, pinned = false, change = "edit", createdAtMs = n.toLong())

        override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
            HostCallResult.Success(ArtifactDetail(record(), texts.indices.reversed().map { version(it + 1) }))
        override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> =
            HostCallResult.Success(ArtifactText(record(), version(version), if (artifactId == "art_1" && texts.isNotEmpty()) texts[version - 1] else created.last().text))
        override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> =
            HostCallResult.Success(ArtifactListRead(created.mapIndexed { i, it -> record("art_${i + 1}", it.title, it.kind) }, complete = true))

        override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String): HostCallResult<ArtifactWrite> {
            updates += expectedVersion to text
            updateFailure?.let { return HostCallResult.Failure(HostCallError(code = it)) }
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
            if (loseNextAnswer) {
                loseNextAnswer = false
                return HostCallResult.Failure(HostCallError(code = "timeout"))
            }
            return HostCallResult.Success(ArtifactWrite(record("art_${created.size}", title, kind), version(1), replayed = false))
        }

        override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?): HostCallResult<ArtifactWrite> =
            error("not used")
        override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean): HostCallResult<ArtifactSavedToWorkspace> =
            error("not used")
    }

    /** Own recomposer: the default one stays bound to the first Robolectric test (Beta21SettingsUsageWorktreesTest). */
    class Ui(content: @Composable () -> Unit) {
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

}
