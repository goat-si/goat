package si.goat.mobile.crash

import android.app.Application
import androidx.compose.runtime.saveable.SaverScope
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.diff.DiffFileLoadState
import si.goat.mobile.features.devtools.diff.DiffRangeSelection
import si.goat.mobile.features.devtools.diff.DiffViewerUiState
import si.goat.mobile.features.devtools.terminal.TerminalAnsiParser
import si.goat.mobile.features.library.memory.memoryRootsSaver
import si.goat.mobile.features.prs.activity.parseUnifiedPatchFiles
import si.goat.mobile.features.richcontent.mermaid.MermaidFlowDirection
import si.goat.mobile.features.richcontent.mermaid.MermaidLayout
import si.goat.mobile.features.richcontent.mermaid.MermaidThemePalette
import si.goat.mobile.features.richcontent.mermaid.renderMermaidBitmapAsync
import si.goat.mobile.features.settings.bot.connectapps.AiTransferBranch
import si.goat.mobile.features.settings.bot.connectapps.HostAiTransfer
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

/** Numbers and shapes that no well-behaved program, computer or saved state sends, and that must not end the app. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NumbersOutOfRangeTest {
    @Test
    fun aProgramThatMovesTheCursorVeryFar() {
        for (count in listOf("2147483647", "99999999999", "9".repeat(40))) {
            for (move in listOf("C", "G")) {
                assertTrue(TerminalAnsiParser.stripAnsi("ab\u001b[$count${move}x").trimEnd().endsWith("x"))
            }
            assertEquals("xb", TerminalAnsiParser.stripAnsi("ab\u001b[${count}Dx"))
        }
        assertEquals("a   x", TerminalAnsiParser.stripAnsi("a\u001b[3Cx"))
        assertEquals("abx", TerminalAnsiParser.stripAnsi("ab\u001b[3Gx"))
    }

    @Test
    fun aThreadIdWithAnImpossibleLength() {
        for (length in listOf(Int.MAX_VALUE, Int.MAX_VALUE - 10, 5)) {
            assertFalse(RustWave2WireAndFindAdapter.parseHostScopedId("::$$length:abc").threadId.isEmpty())
        }
        val whole = RustWave2WireAndFindAdapter.parseHostScopedId("::$3:envthread")
        assertEquals("env" to "thread", whole.environmentId to whole.threadId)
    }

    @Test
    fun aRangeOfLinesInAFileThatGotShorter() {
        val lines = (1..2).map { DiffLineItem("l$it", DiffLineKind.ADDITION, null, it, "line $it") }
        val detail = DiffFileDetail(DiffFileSummaryItem("a.kt", status = DiffFileStatus.MODIFIED, additions = 2, deletions = 0), hunks = listOf(DiffHunkItem("h", "@@", null, 1, 0, 1, 2, lines)))
        val state = DiffViewerUiState(fileState = DiffFileLoadState.Loaded(detail))
        assertNull(state.copy(rangeSelection = DiffRangeSelection(0, 5)).rangeTarget)
        assertNull(state.copy(rangeSelection = DiffRangeSelection(4, 7)).rangeTarget)
        assertEquals(listOf("line 1", "line 2"), state.copy(rangeSelection = DiffRangeSelection(1, 0)).rangeTarget?.lines?.map { it.content })
    }

    @Test
    fun aHunkHeaderWithALineNumberThatDoesNotFit() {
        val rows = parseUnifiedPatchFiles("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -99999999999 +1 @@\n+lost\n@@ -1 +1 @@\n+kept\n").getValue("x")
        assertEquals(listOf("kept"), rows.map { it.text })
    }

    @Test
    fun savedMemoryFoldersWithoutTheLastPath() {
        assertEquals(mapOf("env" to "/a"), memoryRootsSaver.restore(listOf("env", "/a", "other"))?.toMap())
        val saved = with(memoryRootsSaver) { SaverScope { true }.save(checkNotNull(memoryRootsSaver.restore(listOf("env", "/a")))) }
        assertEquals(listOf("env", "/a"), saved)
    }

    @Test
    fun aDiagramWithoutASize() {
        val theme = MermaidThemePalette.from(GoatTokens.LightColors)
        for (size in listOf(Float.NaN, Float.POSITIVE_INFINITY)) {
            val layout = MermaidLayout.GraphLayout(size, 100f, MermaidFlowDirection.entries.first(), emptyList(), emptyList())
            assertNull(runBlocking { renderMermaidBitmapAsync(layout, theme) })
        }
    }

    @Test
    fun aRulingAboutGoogleDataThatCannotBeRead() {
        assertEquals(AiTransferBranch.BLOCKED, HostAiTransfer.parse(JSONObject()).branch)
        assertFalse(HostAiTransfer.parse(JSONObject("""{"policy":"blocked","reason":"gemini_key_billing"}""")).canAttestPaidKey)
    }
}
