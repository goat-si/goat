package si.goat.mobile.features.richcontent.markdown

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.time.Duration

/**
 * Audit N13-101: a document's math setting reaches inline math in every block that draws Markdown text (paragraphs,
 * headings, lists, quotes, tables), as RN passes the flag to the renderer (native/EnrichedMarkdownText.tsx:314-317).
 * With math off, `$x^2$` stays text even when the surrounding scope has math on.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class InlineMathSettingTest {
    @After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    private val markdown = """
        # Heading ${'$'}h^2${'$'}

        Paragraph ${'$'}p^2${'$'} here.

        - item ${'$'}l^2${'$'}

        > quote ${'$'}q^2${'$'}

        | Col |
        |---|
        | cell ${'$'}t^2${'$'} |
    """.trimIndent()

    @Test
    fun mathOffOnTheDocumentKeepsEveryInlineFormulaAsText() {
        val texts = renderTexts(scopeMath = true) { RichMarkdownDocument(markdown, mathRenderingEnabled = false) }
        for (formula in listOf("\$h^2\$", "\$p^2\$", "\$l^2\$", "\$q^2\$", "\$t^2\$")) {
            assertTrue("$formula stays text; saw $texts", texts.any { formula in it })
        }
    }

    @Test
    fun mathOnRendersTheFormulas() {
        val texts = renderTexts(scopeMath = false) { RichMarkdownDocument(markdown, mathRenderingEnabled = true) }
        assertTrue("no raw dollars with math on; saw $texts", texts.none { "\$p^2\$" in it || "\$t^2\$" in it })
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun renderTexts(scopeMath: Boolean, content: @Composable () -> Unit): List<String> {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val frameClock = BroadcastFrameClock()
        val job = Job()
        val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val richScope = RichContentScope(
            host = object : GoatRichContentHost {},
            environmentId = "env-1",
            threadId = "thr-1",
            machineLabel = "Mac",
            mathRenderingEnabled = scopeMath,
        )
        try {
            activity.setContentView(
                ComposeView(activity).apply {
                    setParentCompositionContext(recomposer)
                    setContent {
                        GoatNativeTheme(darkTheme = false) {
                            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                                ProvideRichContent(richScope, content)
                            }
                        }
                    }
                },
            )
            var frame = 0L
            repeat(6) {
                Snapshot.sendApplyNotifications()
                frame += 16_000_000L
                frameClock.sendFrame(frame)
                shadowOf(Looper.getMainLooper()).idle()
            }
            val roots = mutableListOf<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) roots += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(activity.window.decorView)
            return roots.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
            }.flatMap { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } }
        } finally {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }
}
