package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.testsupport.findComposeRoots
import android.os.Looper
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.unit.dp
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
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
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RichMarkdownParityRobolectricTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private val stubHost = object : GoatRichContentHost {}

    private fun makeNavigator(registerThreadFile: Boolean): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            if (registerThreadFile) {
                register(GoatRouteName.ThreadFile) { _ -> }
            }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    @Test
    fun fileLinkIsClickableAndNavigatesToThreadFileOnlyWhenRouteRegisteredAndThreadPresent() {
        val registeredNav = makeNavigator(registerThreadFile = true)
        val scopeWithThread = RichContentScope(
            host = stubHost,
            environmentId = "env-1",
            threadId = "thr-42",
            machineLabel = "Mac Studio",
        )
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides registeredNav) {
                        ProvideRichContent(scopeWithThread) {
                            Box(Modifier.width(360.dp)) {
                                RichMarkdownDocument("Open [app](file:///repo/src/app.ts#L10-L20)")
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val annotated = nodes
                .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }
                .firstOrNull { it.text.contains("Open app") }
            assertNotNull("Expected rendered text 'Open app'", annotated)
            val clickableLinks = annotated!!.getLinkAnnotations(0, annotated.length)
                .map { it.item }
                .filterIsInstance<LinkAnnotation.Clickable>()
            assertEquals("File link must be clickable when ThreadFile is registered and scope has thread", 1, clickableLinks.size)
            clickableLinks.single().linkInteractionListener?.onClick(clickableLinks.single())
            assertEquals(
                GoatRoute.ThreadFile(
                    scope = GoatFilesScope(environmentId = "env-1", threadId = "thr-42"),
                    path = listOf("", "repo", "src", "app.ts"),
                    line = 10,
                ),
                registeredNav.topRoute,
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun fileLinkStaysPlainTextWhenRouteUnregisteredOrScopeHasNoThread() {
        // Case A: ThreadFile route NOT registered (current trunk state) -> plain text.
        val unregisteredNav = makeNavigator(registerThreadFile = false)
        val scopeWithThread = RichContentScope(stubHost, "env-1", "thr-42", "Mac Studio")
        assertFileLinkIsPlainText(unregisteredNav, scopeWithThread)

        // Case B: ThreadFile route registered, but scope has threadId = null (e.g. artifact viewer) -> plain text.
        val registeredNav = makeNavigator(registerThreadFile = true)
        val scopeWithoutThread = RichContentScope(stubHost, "env-1", threadId = null, "Mac Studio")
        assertFileLinkIsPlainText(registeredNav, scopeWithoutThread)
    }

    private fun assertFileLinkIsPlainText(navigator: GoatNavigator, scope: RichContentScope) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ProvideRichContent(scope) {
                            Box(Modifier.width(360.dp)) {
                                RichMarkdownDocument("Open [app](src/app.ts#L10)")
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val annotated = nodes
                .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }
                .firstOrNull { it.text.contains("Open app") }
            assertNotNull("Expected rendered plain text 'Open app'", annotated)
            val clickableLinks = annotated!!.getLinkAnnotations(0, annotated.length)
            assertTrue("File link must stay plain text when gated off, got $clickableLinks", clickableLinks.isEmpty())
            assertNull("Navigator stack must remain empty", navigator.topRoute)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(root: View): List<SemanticsNode> {
        Snapshot.sendApplyNotifications()
        val looper = shadowOf(Looper.getMainLooper())
        repeat(6) {
            looper.idleFor(Duration.ofMillis(16))
            Snapshot.sendApplyNotifications()
        }
        looper.idle()
        return findComposeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }
}
