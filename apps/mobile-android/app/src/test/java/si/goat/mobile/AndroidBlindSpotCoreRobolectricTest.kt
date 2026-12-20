package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import java.time.Duration
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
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
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatDetentSheet
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoutePresentation
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.presentation
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import kotlin.math.abs

/**
 * Focused Robolectric Compose UI verification for synchronized Markdown table columns (P0-05)
 * and GoatDetentSheet multi-detent Pair layout (P0-09).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidBlindSpotCoreRobolectricTest {

    @After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @OptIn(ExperimentalComposeUiApi::class)
    @Test
    fun markdownTableSynchronizesColumnLeftAndWidthAcrossKoreanHeaderAndBodyRows() {
        val markdown = """
            | 항목 | 매우 긴 한국어 설명 컬럼입니다 | 상태 |
            |:---|:---:|---:|
            | A | 짧음 | 완료 |
            | 긴항목이름 | 중간길이 | 대기중 |
        """.trimIndent()

        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ProvideRichContent(
                            RichContentScope(
                                environmentId = "env-1",
                                threadId = null,
                                machineLabel = "Mac",
                                host = object : GoatRichContentHost {},
                            ),
                        ) {
                            Box(Modifier.width(390.dp)) {
                                RichMarkdownDocument(markdown = markdown)
                            }
                        }
                    }
                }
            }
            pumpCompose(activity, frames = 80)
            val nodes = allSemanticsNodes(activity)

            fun nodeFor(label: String): SemanticsNode =
                nodes.firstOrNull { node ->
                    node.config.getOrNull(SemanticsProperties.Text)
                        ?.any { it.text == label } == true
                } ?: error("Missing semantics node for '$label'")

            val col0Header = nodeFor("항목").boundsInRoot
            val col0Row1 = nodeFor("A").boundsInRoot
            val col0Row2 = nodeFor("긴항목이름").boundsInRoot

            val col1Header = nodeFor("매우 긴 한국어 설명 컬럼입니다").boundsInRoot
            val col1Row1 = nodeFor("짧음").boundsInRoot
            val col1Row2 = nodeFor("중간길이").boundsInRoot

            val col2Header = nodeFor("상태").boundsInRoot
            val col2Row1 = nodeFor("완료").boundsInRoot
            val col2Row2 = nodeFor("대기중").boundsInRoot

            // Every cell in the same column MUST share identical track left & width (tolerance <= 1px).
            assertTrue("Col 0 left mismatch: $col0Header vs $col0Row1", abs(col0Header.left - col0Row1.left) <= 1f)
            assertTrue("Col 0 left mismatch: $col0Header vs $col0Row2", abs(col0Header.left - col0Row2.left) <= 1f)
            assertTrue("Col 0 width mismatch: $col0Header vs $col0Row1", abs(col0Header.width - col0Row1.width) <= 1f)

            assertTrue("Col 1 left mismatch: $col1Header vs $col1Row1", abs(col1Header.left - col1Row1.left) <= 1f)
            assertTrue("Col 1 left mismatch: $col1Header vs $col1Row2", abs(col1Header.left - col1Row2.left) <= 1f)
            assertTrue("Col 1 width mismatch: $col1Header vs $col1Row1", abs(col1Header.width - col1Row1.width) <= 1f)

            assertTrue("Col 2 left mismatch: $col2Header vs $col2Row1", abs(col2Header.left - col2Row1.left) <= 1f)
            assertTrue("Col 2 left mismatch: $col2Header vs $col2Row2", abs(col2Header.left - col2Row2.left) <= 1f)
            assertTrue("Col 2 width mismatch: $col2Header vs $col2Row1", abs(col2Header.width - col2Row1.width) <= 1f)

            // Column tracks strictly progress left-to-right without overlap.
            assertTrue(col0Header.right <= col1Header.left + 1f)
            assertTrue(col1Header.right <= col2Header.left + 1f)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    @Test
    fun pairDetentSheetRendersFormAndPrimaryActionButtonInsideVisibleBounds() {
        val presentation = GoatRouteName.Pair.presentation as GoatRoutePresentation.FormSheet
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = true) {
                    Box(Modifier.fillMaxSize()) {
                        GoatDetentSheet(
                            presentation = presentation,
                            title = "Pair a machine",
                            isTop = true,
                            backProgress = 0f,
                            dismissRequests = 0,
                            onDismissed = {},
                        ) {
                            Column(Modifier.fillMaxSize()) {
                                Text("Invite code")
                                Spacer(Modifier.weight(1f))
                                Button(onClick = {}, modifier = Modifier.fillMaxWidth()) {
                                    Text("Continue pairing")
                                }
                            }
                        }
                    }
                }
            }
            pumpCompose(activity, frames = 80)
            val nodes = allSemanticsNodes(activity)
            val inputLabel = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == "Invite code" } == true
            }
            val primaryCta = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == "Continue pairing" } == true
            }
            assertNotNull("Expected Invite code label inside Pair GoatDetentSheet", inputLabel)
            assertNotNull("Expected primary CTA inside Pair GoatDetentSheet", primaryCta)
            val rootHeight = activity.window.decorView.height.toFloat()
            assertTrue(
                "Primary CTA bottom ${primaryCta!!.boundsInRoot.bottom} must stay within window $rootHeight",
                primaryCta.boundsInRoot.bottom <= rootHeight + 2f,
            )
            assertTrue(
                "Primary CTA height must be non-zero (was ${primaryCta.boundsInRoot.height})",
                primaryCta.boundsInRoot.height > 0f,
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun pumpCompose(activity: ComponentActivity, frames: Int = 12) {
        val looper = shadowOf(Looper.getMainLooper())
        repeat(frames) {
            Snapshot.sendApplyNotifications()
            looper.idleFor(Duration.ofMillis(16))
            findComposeRoots(activity.window.decorView).forEach { it.measureAndLayoutForTest() }
        }
        looper.idle()
    }

    private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun allSemanticsNodes(activity: ComponentActivity): List<SemanticsNode> =
        findComposeRoots(activity.window.decorView).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
        }
}
