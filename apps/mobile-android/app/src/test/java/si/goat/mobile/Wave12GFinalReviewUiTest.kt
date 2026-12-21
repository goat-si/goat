package si.goat.mobile

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.agents.*
import si.goat.mobile.features.library.projects.*
import si.goat.mobile.features.prs.review.PRInlineReviewScreen
import si.goat.mobile.features.inbox.PreviewReviewDecisionsRepository
import si.goat.mobile.features.prs.review.ReviewAndDecisionsViewModel
import si.goat.mobile.features.prs.review.ReviewDiffParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.app.MainActivity

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GFinalReviewUiTest {
    @Before fun useAndroidMain() = Dispatchers.resetMain()

    private lateinit var root: RootForTest

    private fun node(label: String): SemanticsNode {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return collect(root.semanticsOwner.rootSemanticsNode).single {
            label in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        }
    }

    private fun mounted(content: @Composable () -> Unit, verify: () -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            idle()
            verify()
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    /** apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:477,497. */
    @Test fun readOnlyCheckoutDisablesJustItsButtonAndGroupRemoval() {
        val a = ProjectCheckout("a", "goat", "a", "A", "/a")
        val b = ProjectCheckout("b", "goat", "b", "B", "/b", canOperate = false)
        val group = ProjectGroup("group", "goat", listOf(a, b))
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(listOf(group)))
        mounted({ ProjectsManagerScreen(vm) }) {
            assertFalse(SemanticsProperties.Disabled in node("Remove checkout /a").config)
            assertTrue(SemanticsProperties.Disabled in node("Remove checkout /b").config)
            assertTrue(SemanticsProperties.Disabled in node("Remove this project everywhere").config)
        }
    }

    /** apps/mobile/src/features/threads/floating-working-control.tsx:510-512. */
    @Test fun longLabelLeavesRoomForAgentCountAndStop() {
        val tasks = listOf(BackgroundTask("cmd", "command", "command", null))
        val stop = requireNotNull(CapsuleStopPolicy.resolve(null, tasks, false, true))
        val pill = SubagentPillSegment("1/2", "agents")
        mounted({ SubagentFloatingCapsule(pill, "command ".repeat(80), stop, {}, {}) }) {
            val counter = node(pill.accessibilityLabel).boundsInRoot
            val action = node(stop.accessibilityLabel).boundsInRoot
            assertTrue(counter.width >= 48 * 2f)
            assertTrue(action.width >= 48 * 2f)
            assertTrue(counter.right <= action.left)
        }
    }

    /** apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:55-86. */
    @Test fun consecutiveLinesTouchAndHunksRemainSeparated() {
        val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
        val patch = "@@ -1,2 +1,2 @@\n a\n b\n@@ -9 +9 @@\n c"
        vm.loadReview("git:branch-range", "Changes", listOf(ReviewDiffParser.parseFilePatch("f", "a.kt", patch)))
        mounted({ PRInlineReviewScreen(vm) }) {
            val first = node("Line 1").boundsInRoot
            val second = node("Line 2").boundsInRoot
            val next = node("Line 9").boundsInRoot
            assertTrue(first.height > 0f)
            assertEquals(first.bottom, second.top, 0f)
            assertTrue(second.bottom < next.top)
        }
    }
}
