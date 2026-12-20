package si.goat.mobile.features.richcontent.markdown

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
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
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.richcontent.genui.card.budgetedGenUiFenceOffsets
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Robolectric tests for `parseRichBlocks`, `RichMarkdownDocument`, `RichFenceBlock`, and
 * `RichFeedFence` GenUI budget wiring (8 cards, 256 KiB UTF-8, `<details>` fold depth 8 vs 9,
 * invalid-final fallback code block, and over-budget code fallback).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RichMarkdownGenUiBudgetRobolectricTest {

    @org.junit.After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    private fun cardFence(id: String, body: String = "x", lang: String = "genui"): String =
        "```$lang\n{\"version\":1,\"cardId\":\"$id\",\"root\":{\"type\":\"text\",\"id\":\"t\",\"text\":\"$body\"}}\n```\n"

    private fun allFences(blocks: List<RichBlock>): List<RichBlock.Fence> = buildList {
        for (block in blocks) {
            when (block) {
                is RichBlock.Fence -> add(block)
                is RichBlock.Details -> addAll(allFences(block.children))
                else -> Unit
            }
        }
    }

    private fun makeNavigator(): GoatNavigator =
        GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())

    @Test
    fun foldedCardOffsetsMatchTheOriginalMessageAndFeedPlan() {
        val prefix = "Intro\n\n<details>\n<summary>More</summary>\n\n" +
            "<details open>\n<summary>Nested</summary>\n\n"
        val markdown = prefix + cardFence("nested") + "</details>\n</details>"
        val fence = allFences(parseRichBlocks(markdown)).single()
        assertTrue(fence.budgetedGenUi)
        assertEquals(setOf(prefix.length), budgetedGenUiFenceOffsets(markdown))
        assertEquals(prefix.length, fence.sourceOffset)
    }

    @Test
    fun parseRichBlocksEnforcesEightCardBudgetAcrossDetailsFolds() {
        val eight = { from: Int -> (0 until 8).joinToString("\n") { n -> cardFence("c${from + n}") } }
        val markdown = eight(0) + "\n<details>\n<summary>More</summary>\n\n" + eight(8) + "\n</details>\n"

        val blocks = parseRichBlocks(markdown, streaming = false)
        val topFences = blocks.filterIsInstance<RichBlock.Fence>()
        val fold = blocks.filterIsInstance<RichBlock.Details>().single()
        val foldFences = fold.children.filterIsInstance<RichBlock.Fence>()

        assertEquals(8, topFences.count { it.budgetedGenUi })
        assertEquals(8, foldFences.size)
        assertEquals(0, foldFences.count { it.budgetedGenUi })
    }

    @Test
    fun parseRichBlocksHonoursFoldDepthEightVsNineAndBoundsHostileNesting() {
        val depth8 = "<details>\n<summary>d</summary>\n\n".repeat(8) +
            cardFence("inside8") +
            "\n</details>\n".repeat(8) +
            "\n" + cardFence("after8")
        val fences8 = allFences(parseRichBlocks(depth8, streaming = false))
        assertEquals(2, fences8.size)
        assertTrue("Card inside depth-8 fold is budgeted", fences8[0].budgetedGenUi)
        assertTrue("Card after depth-8 fold still receives remaining budget", fences8[1].budgetedGenUi)

        val depth9 = "<details>\n<summary>d</summary>\n\n".repeat(9) +
            cardFence("inside9") +
            "\n</details>\n".repeat(9) +
            "\n" + cardFence("after9")
        val fences9 = allFences(parseRichBlocks(depth9, streaming = false))
        assertEquals(2, fences9.size)
        assertTrue("Depth-9 fold keeps what remained before it", fences9[0].budgetedGenUi)
        assertFalse("Card after a depth-9 fold gets zero budget", fences9[1].budgetedGenUi)

        val hostile = "<details>\n<summary>x</summary>\n\n".repeat(3_200) +
            "deep" +
            "\n</details>\n".repeat(3_200) +
            "\n" + cardFence("afterHostile")
        val hostileBlocks = parseRichBlocks(hostile, streaming = false)
        assertTrue(hostileBlocks.isNotEmpty())
        val afterHostile = hostileBlocks.filterIsInstance<RichBlock.Fence>().last()
        assertFalse("Card after hostile nesting must stay a code block", afterHostile.budgetedGenUi)
    }

    @Test
    fun parseRichBlocksEnforces256KiBUtf8BudgetAcrossFolds() {
        val cjk = "\uAC00".repeat(13_500) // 40,500 UTF-8 bytes
        val sixTop = (0 until 6).joinToString("\n") { i -> cardFence("b$i", body = cjk) }
        val markdown = sixTop + "\n<details>\n<summary>Fold</summary>\n\n" +
            cardFence("b6", body = cjk) +
            "\n</details>\n"
        val fences = allFences(parseRichBlocks(markdown, streaming = false))
        assertEquals(7, fences.size)
        assertEquals(6, fences.count { it.budgetedGenUi })
        assertFalse("7th card crossing 256 KiB UTF-8 must stay a code block", fences.last().budgetedGenUi)
    }

    @Test
    fun richMarkdownDocumentRendersEightCardsAndNinthOverBudgetAsCodeBlock() {
        val markdown = (0 until 9).joinToString("\n") { i ->
            cardFence("c$i", body = "Card $i", lang = if (i % 2 == 0) "genui" else "interactive-card")
        }
        val navigator = makeNavigator()
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            RichMarkdownDocument(markdown)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            for (i in 0 until 8) {
                assertNotNull(
                    "Card c$i should render natively",
                    nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "genui-card-c$i" },
                )
            }
            assertNull(
                "9th card c8 must not render as a GenUI card",
                nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "genui-card-c8" },
            )
            val allText = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertTrue("9th card must render as a code block labelled Genui", allText.any { it == "Genui" })
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun invalidFinalGenUiCardRendersReadOnlyCodeBlockFallback() {
        val markdown = "```genui\n{\"version\":999,\"bad\":true}\n```"
        val navigator = makeNavigator()
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            RichMarkdownDocument(markdown)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val allText = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertTrue("Invalid final card must fall back to HighlightedCodeBlock", allText.any { it == "Genui" })
            assertTrue(allText.any { it.contains("\"version\":999") })
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun richFeedFenceRespectsBudgetedGenUiFlag() {
        val json = """{"version":1,"cardId":"feed-card","root":{"type":"text","id":"t","text":"From feed"}}"""
        val navigator = makeNavigator()

        // budgetedGenUi = true -> renders native GenUI card.
        val c1 = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = c1.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            RichFeedFence(info = "genui", code = json, streaming = false, budgetedGenUi = true)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull(nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "genui-card-feed-card" })
        } finally {
            c1.pause().stop().destroy()
        }

        // budgetedGenUi = false -> renders read-only code block.
        val c2 = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = c2.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            RichFeedFence(info = "genui", code = json, streaming = false, budgetedGenUi = false)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            assertNull(nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "genui-card-feed-card" })
            val allText = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertTrue(allText.any { it == "Genui" })
        } finally {
            c2.pause().stop().destroy()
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

    private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }
}
