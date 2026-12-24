package si.goat.mobile.features.richcontent.markdown

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.time.Duration

/** Artifact links drawn with real fonts, Light and Dark. Set ARTIFACT_LINK_RENDER_DIR to write PNGs. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h420dp-xxhdpi")
class ArtifactLinkRenderTest {
    private val known = "art_" + "5e".repeat(16)
    private val unknown = "art_" + "7f".repeat(16)
    private val markdown = """
        The report is ready: [Flicker report](goat-artifact://v1/$known)

        The first draft is [Flicker report](goat-artifact://v1/$known?version=1), and the other machine keeps [Release checklist](goat-artifact://v1/$unknown?host=peer-b).

        A link with anything else in it stays text: [broken](goat-artifact://v1/$known?token=x)
    """.trimIndent()

    @Test
    fun chipsNameTheArtifactItsKindAndItsVersion() {
        KnownArtifacts.remember(ArtifactRecord(known, "Sidebar flicker report", "html", 2, "v2", 2, 1))
        for (dark in listOf(false, true)) {
            val texts = draw(dark)
            for (label in listOf("Sidebar flicker report \u00b7 HTML", "Sidebar flicker report \u00b7 HTML \u00b7 v1", "Release checklist")) {
                assertTrue("$label not in $texts", texts.any { it == label })
            }
        }
    }

    private fun draw(dark: Boolean): List<String> {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.ArtifactViewer) { } }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val scope = RichContentScope(host = PreviewGoatCoreClient(), environmentId = "env-1", threadId = "thr-here", machineLabel = "Mac")
        try {
            activity.setContent {
                GoatNativeTheme(darkTheme = dark) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ProvideRichContent(scope) {
                            Box(Modifier.fillMaxWidth().background(GoatTheme.colors.screen).padding(16.dp)) { RichMarkdownDocument(markdown) }
                        }
                    }
                }
            }
            repeat(4) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300)) }
            val root = activity.window.decorView
            System.getenv("ARTIFACT_LINK_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let { dir ->
                val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
                root.draw(Canvas(bitmap))
                File(dir).mkdirs()
                File(dir, "headless-android-artifact-links-${if (dark) "dark" else "light"}.png").outputStream()
                    .use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
            }
            val owners = mutableListOf<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) owners += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(root)
            return owners.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
                .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }
}
