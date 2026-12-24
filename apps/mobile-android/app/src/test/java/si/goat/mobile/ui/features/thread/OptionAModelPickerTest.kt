package si.goat.mobile.ui.features.thread

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.File
import si.goat.mobile.features.threads.detail.ComposerProviderGlyph
import si.goat.mobile.features.threads.detail.ComposerProviderMarks
import si.goat.mobile.features.threads.detail.ModelPickerStage
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PersistenceSource
import si.goat.mobile.features.threads.detail.composerChipAccessibilityLabel
import si.goat.mobile.features.threads.detail.composerChipIndicators
import si.goat.mobile.features.threads.detail.composerProviderGlyph
import si.goat.mobile.features.threads.detail.modelRowColors

/**
 * Wave 7B: Option A one-sheet, two-stage model and effort picker (DESIGN.md §5.1, PHIL-01/02/04/07),
 * mirroring the React Native picker (#6356).
 */
class OptionAModelPickerTest {

    private val sonnet = ComposerModelOption(
        id = "claude-sonnet-4",
        label = "Claude Sonnet 4",
        provider = "Anthropic",
        efforts = listOf("Standard", "High", "Max"),
        modes = listOf("Code", "Plan", "Ask"),
    )
    private val astra = ComposerModelOption(
        id = "gpt-6.3-astra",
        label = "GPT-6.3 Astra",
        provider = "OpenAI",
        efforts = listOf("Medium", "High", "Extra High", "Persistent"),
        modes = listOf("Standard", "Fast", "Ultrafast", "Persistent"),
    )
    private val neon = ComposerModelOption(
        id = "gemini-4-neon",
        label = "Gemini 4 Neon",
        provider = "Google",
        efforts = listOf("Low", "Medium"),
        modes = listOf("Code", "Research"),
    )
    private val models = listOf(sonnet, astra, neon)
    private val initial = ComposerSelection(
        modelId = "claude-sonnet-4",
        modelLabel = "Claude Sonnet 4",
        effort = "High",
        mode = "Code",
    )

    @Test
    fun sameModelSlugKeepsTheChosenProviderInstance() {
        val first = sonnet.copy(providerInstanceId = "first")
        val second = sonnet.copy(providerInstanceId = "second")
        val initial = ComposerSelection(first.id, first.label, "High", "Code", first.providerInstanceId)
        val picked = ModelPickerState.open(initial).chooseModel(second)
        assertEquals("second", picked.committedSelection()?.providerInstanceId)
        assertFalse(ModelPickerState.rowMarking(first, picked.draft).selectedFill)
        assertTrue(ModelPickerState.rowMarking(second, picked.draft).selectedFill)
        assertEquals("second", picked.chooseEffort("Max", second).draft.providerInstanceId)
    }

    @Test
    fun opensOnStageOneAndSwitchesToTheModelListInTheSameSheet() {
        val state = ModelPickerState.open(initial)
        assertEquals(ModelPickerStage.EFFORT, state.stage)
        val list = state.openModelList()
        assertEquals(ModelPickerStage.MODELS, list.stage)
        assertEquals("opening the list keeps the draft", initial, list.draft)
    }

    @Test
    fun backOnStageTwoFoldsToStageOneAndBackOnStageOneCloses() {
        val list = ModelPickerState.open(initial).openModelList().updateQuery("gem")
        val folded = list.back()
        assertNotNull("Back inside Stage 2 must fold, not dismiss", folded)
        assertEquals(ModelPickerStage.EFFORT, folded!!.stage)
        assertEquals("", folded.query)
        assertNull("Back on Stage 1 closes the sheet", folded.back())
    }

    @Test
    fun choosingAModelReturnsToStageOneAndCarriesSupportedEffortAndMode() {
        val chosen = ModelPickerState.open(initial).openModelList().chooseModel(astra)
        assertEquals(ModelPickerStage.EFFORT, chosen.stage)
        assertEquals("gpt-6.3-astra", chosen.draft.modelId)
        assertEquals("GPT-6.3 Astra", chosen.draft.modelLabel)
        assertEquals("High is supported by Astra and carries over", "High", chosen.draft.effort)
        assertEquals("Code is not an Astra mode, so its default applies", "Standard", chosen.draft.mode)

        val toNeon = chosen.chooseModel(neon)
        assertEquals("High is missing on Neon, so the first rail step applies", "Low", toNeon.draft.effort)
        assertEquals("Code", toNeon.draft.mode)
    }

    @Test
    fun commitsOnlyAChangedDraftWhenTheSheetCloses() {
        val state = ModelPickerState.open(initial)
        assertNull("an untouched sheet commits nothing", state.committedSelection())
        val changed = state.chooseEffort("Max", sonnet)
        assertEquals(initial.copy(effort = "Max"), changed.committedSelection())
        assertNull("changing back to the original commits nothing", changed.chooseEffort("High", sonnet).committedSelection())
        val modeChanged = state.chooseMode("Plan")
        assertEquals("Plan", modeChanged.committedSelection()?.mode)
    }

    @Test
    fun stageTwoGroupsByProviderAndFiltersBySearch() {
        val all = ModelPickerState.groups(models, "")
        assertEquals(listOf("Anthropic", "OpenAI", "Google"), all.map { it.provider })
        val filtered = ModelPickerState.groups(models, "  astra ")
        assertEquals(listOf("OpenAI"), filtered.map { it.provider })
        assertEquals(listOf("gpt-6.3-astra"), filtered.single().models.map { it.id })
        assertEquals(listOf("Google"), ModelPickerState.groups(models, "google").map { it.provider })
        assertTrue(ModelPickerState.groups(models, "no such model").isEmpty())
    }

    @Test
    fun selectedModelRowUsesTheFillOnlyWithoutCheckmarkOrBorder() {
        val selected = ModelPickerState.rowMarking(sonnet, initial)
        assertTrue(selected.selectedFill)
        assertFalse("PHIL-01: a filled row carries no checkmark", selected.trailingCheckmark)
        assertFalse("PHIL-01: a filled row carries no border", selected.border)
        val other = ModelPickerState.rowMarking(astra, initial)
        assertFalse(other.selectedFill)
        assertFalse(other.trailingCheckmark)
    }

    @Test
    fun effortRailExcludesPersistentWhichIsItsOwnInfinityOption() {
        assertEquals(listOf("Medium", "High", "Extra High"), ModelPickerState.effortSteps(astra))
        assertEquals(listOf("Standard", "High", "Max"), ModelPickerState.effortSteps(sonnet))
        assertTrue(ModelPickerState.effortSteps(null).isEmpty())
    }

    @Test
    fun optionsSummaryIsSilentAtTheDefault() {
        assertNull(ModelPickerState.optionsSummary(initial, sonnet))
        val astraDefault = initial.copy(modelId = astra.id, modelLabel = astra.label, mode = "Standard")
        assertNull(ModelPickerState.optionsSummary(astraDefault, astra))
        assertEquals("Fast", ModelPickerState.optionsSummary(astraDefault.copy(mode = "Fast"), astra))
        assertEquals("Persistent", ModelPickerState.optionsSummary(astraDefault.copy(mode = "Persistent"), astra))
        assertEquals("Plan", ModelPickerState.optionsSummary(initial.copy(mode = "Plan"), sonnet))
    }

    @Test
    fun composerChipIsSilentAtDefaultsAndShowsBoltOrInfinityOnlyWhenChosen() {
        val default = composerChipIndicators(initial, sonnet)
        assertEquals(0, default.speedBolts)
        assertFalse(default.persistent)
        assertEquals("High", default.effortLabel)
        assertNull("PHIL-02: the default mode shows nothing", default.modeLabel)

        val astraSelection = initial.copy(modelId = astra.id, modelLabel = astra.label, mode = "Standard")
        val standard = composerChipIndicators(astraSelection, astra)
        assertEquals("Standard speed shows no bolt", 0, standard.speedBolts)
        assertNull(standard.modeLabel)

        val fast = composerChipIndicators(astraSelection.copy(mode = "Fast"), astra)
        assertEquals(1, fast.speedBolts)
        assertNull("the bolt alone says Fast", fast.modeLabel)
        assertEquals(2, composerChipIndicators(astraSelection.copy(mode = "Ultrafast"), astra).speedBolts)

        val persistent = composerChipIndicators(astraSelection.copy(mode = "Persistent"), astra)
        assertTrue(persistent.persistent)
        assertNull("infinity replaces the effort label", persistent.effortLabel)
        assertEquals(0, persistent.speedBolts)

        val plan = composerChipIndicators(initial.copy(mode = "Plan"), sonnet)
        assertEquals("Plan", plan.modeLabel)
        assertEquals(0, plan.speedBolts)

        val label = composerChipAccessibilityLabel(astraSelection.copy(mode = "Fast"), fast)
        assertTrue(label.startsWith("Model GPT-6.3 Astra, Fast, Effort High"))
    }

    @Test
    fun providerMarksResolveToRealMarksOrANeutralGlyph() {
        assertEquals(ComposerProviderGlyph.ANTHROPIC, composerProviderGlyph("Anthropic"))
        assertEquals(ComposerProviderGlyph.OPENAI, composerProviderGlyph("OpenAI"))
        assertEquals(ComposerProviderGlyph.OPENAI, composerProviderGlyph("", "gpt-6.3-astra"))
        assertEquals(ComposerProviderGlyph.NEUTRAL, composerProviderGlyph("Google", "gemini-4-neon"))
        assertTrue(ComposerProviderMarks.Claude.root.size > 0)
        assertTrue(ComposerProviderMarks.OpenAi.root.size > 0)
    }

    @Test
    fun sheetSourceKeepsOneSheetGrammarAndBackFolding() {
        val sheets = source("ThreadComposerSheets.kt")
        assertFalse("legacy horizontal pill rows are gone", sheets.contains("GoatFilterPill"))
        assertTrue("Back is owned by the sheet so Stage 2 can fold", sheets.contains("shouldDismissOnBackPress = false"))
        assertTrue(sheets.contains("BackHandler("))
        assertEquals("exactly one ModalBottomSheet hosts both picker stages", 1, Regex("""ModalBottomSheet\(\s*onDismissRequest = ::finish""").findAll(sheets).count())

        val rowBody = functionBody(sheets, "private fun ModelListRow(")
        assertFalse("model rows carry no checkmark (PHIL-01)", Regex("""Icons\.\w+\.\w*Check""").containsMatchIn(rowBody))
        assertFalse("model rows carry no border (PHIL-01)", rowBody.contains("BorderStroke") || rowBody.contains(".border("))

        val components = source("ThreadComposerComponents.kt")
        val chipBody = functionBody(components, "internal fun ComposerCompactModelTrigger(")
        assertFalse("composer chip is borderless (INV-03)", chipBody.contains("BorderStroke"))
        assertTrue("composer chip keeps the 48dp target", chipBody.contains("GoatLayout.MinTouchTarget"))
        assertFalse("the bar no longer uses the outlined button chip", components.contains("OutlinedButton("))
    }

    @Test
    fun selectedModelRowFillKeepsControlContrastAgainstTheCard() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            val selected = modelRowColors(ModelPickerState.rowMarking(sonnet, initial), palette)
            assertTrue("selected fill vs card", contrast(selected.container, palette.card) >= 3.0)
            assertTrue("selected title ink", contrast(selected.content, selected.container) >= 4.5)
            assertTrue("selected subtitle ink", contrast(selected.secondaryContent, selected.container) >= 4.5)
            val resting = modelRowColors(ModelPickerState.rowMarking(astra, initial), palette)
            assertEquals(Color.Transparent, resting.container)
            assertTrue(contrast(resting.secondaryContent, palette.card) >= 4.5)
        }
    }

    @Test
    fun effortRailMapsDragAndTapPositionsToDiscreteSteps() {
        val width = 300f
        assertEquals(0, ModelPickerState.effortIndexAt(0f, width, 3))
        assertEquals(0, ModelPickerState.effortIndexAt(99f, width, 3))
        assertEquals(1, ModelPickerState.effortIndexAt(100f, width, 3))
        assertEquals(2, ModelPickerState.effortIndexAt(299f, width, 3))
        assertEquals("dragging past the rim clamps to the top step", 2, ModelPickerState.effortIndexAt(420f, width, 3))
        assertEquals("dragging past the start clamps to the first step", 0, ModelPickerState.effortIndexAt(-12f, width, 3))
        assertEquals(-1, ModelPickerState.effortIndexAt(10f, width, 0))

        // A drag from left to right crosses every stop once, in order.
        val visited = listOf(5f, 60f, 120f, 180f, 240f, 295f)
            .map { ModelPickerState.effortIndexAt(it, width, 3) }
            .fold(mutableListOf<Int>()) { acc, index -> if (acc.lastOrNull() != index) acc += index; acc }
        assertEquals(listOf(0, 1, 2), visited)

        var state = ModelPickerState.open(initial)
        visited.forEach { index -> state = state.chooseEffort(ModelPickerState.effortSteps(sonnet)[index], sonnet) }
        assertEquals("Max", state.draft.effort)
    }

    @Test
    fun effortRailMirrorsPointerMappingInRightToLeftLayouts() {
        val width = 300f
        // RTL draws the first step at the right edge, so the rightmost touch is the first step.
        assertEquals(0, ModelPickerState.effortIndexAt(295f, width, 3, rtl = true))
        assertEquals(1, ModelPickerState.effortIndexAt(150f, width, 3, rtl = true))
        assertEquals(2, ModelPickerState.effortIndexAt(5f, width, 3, rtl = true))
        assertEquals(2, ModelPickerState.effortIndexAt(-20f, width, 3, rtl = true))
        assertEquals(0, ModelPickerState.effortIndexAt(340f, width, 3, rtl = true))
        // A right-to-left drag in RTL crosses the stops in the same order as a left-to-right drag in LTR.
        val visited = listOf(295f, 240f, 180f, 120f, 60f, 5f)
            .map { ModelPickerState.effortIndexAt(it, width, 3, rtl = true) }
            .fold(mutableListOf<Int>()) { acc, index -> if (acc.lastOrNull() != index) acc += index; acc }
        assertEquals(listOf(0, 1, 2), visited)
        listOf(5f, 150f, 295f).forEach { x ->
            assertEquals(
                ModelPickerState.effortIndexAt(width - x, width, 3),
                ModelPickerState.effortIndexAt(x, width, 3, rtl = true),
            )
        }
    }

    @Test
    fun effortRailAccessibilityAdjustmentClampsToSteps() {
        assertEquals(1, ModelPickerState.effortIndexForProgress(1.4f, 3))
        assertEquals(2, ModelPickerState.effortIndexForProgress(1.6f, 3))
        assertEquals(2, ModelPickerState.effortIndexForProgress(9f, 3))
        assertEquals(0, ModelPickerState.effortIndexForProgress(-1f, 3))
        assertEquals(-1, ModelPickerState.effortIndexForProgress(0f, 0))
    }

    @Test
    fun persistentOfferedOnlyAsEffortStaysReachableAndClearsOnAnEffortStep() {
        val effortOnly = astra.copy(modes = listOf("Standard", "Fast"))
        assertEquals(PersistenceSource.EFFORT, ModelPickerState.persistenceSource(effortOnly))
        assertEquals(
            listOf("Standard", "Fast", "Persistent"),
            ModelPickerState.optionEntries(effortOnly).map { it.label },
        )
        val start = ModelPickerState.open(initial).chooseModel(effortOnly)
        val on = start.togglePersistent(effortOnly)
        assertEquals("Persistent", on.draft.effort)
        assertEquals("Persistent", ModelPickerState.optionsSummary(on.draft, effortOnly))
        assertTrue(composerChipIndicators(on.draft, effortOnly).persistent)

        val off = on.chooseEffort("Medium", effortOnly)
        assertFalse(ModelPickerState.isPersistent(off.draft))
        assertEquals("Medium", composerChipIndicators(off.draft, effortOnly).effortLabel)
        assertEquals("toggling off returns to a rail step", "High", on.togglePersistent(effortOnly).draft.effort)
    }

    @Test
    fun persistentOfferedAsModeClearsWhenAnOrdinaryEffortIsChosen() {
        val modeOnly = astra.copy(efforts = listOf("Medium", "High", "Extra High"))
        assertEquals(PersistenceSource.MODE, ModelPickerState.persistenceSource(modeOnly))
        val start = ModelPickerState.open(initial).chooseModel(modeOnly)
        val on = start.togglePersistent(modeOnly)
        assertEquals("Persistent", on.draft.mode)
        assertNull(composerChipIndicators(on.draft, modeOnly).effortLabel)

        val off = on.chooseEffort("Extra High", modeOnly)
        assertEquals("leaving Persistent returns to the default mode", "Standard", off.draft.mode)
        val chip = composerChipIndicators(off.draft, modeOnly)
        assertFalse(chip.persistent)
        assertEquals("Extra High", chip.effortLabel)
        assertEquals("Standard", on.togglePersistent(modeOnly).draft.mode)
        assertEquals(PersistenceSource.NONE, ModelPickerState.persistenceSource(sonnet))
        assertTrue(ModelPickerState.optionEntries(sonnet).none { it.persistent })
    }

    @Test
    fun sheetSourceDragsTheRailClosesOnFailedCommitAndScrollsStageOne() {
        val sheets = source("ThreadComposerSheets.kt")
        val rail = functionBody(sheets, "private fun EffortRail(")
        assertTrue("rail drags across stops", rail.contains("detectHorizontalDragGestures"))
        assertTrue("rail maps pointers with the layout direction", rail.contains("LocalLayoutDirection.current") && Regex("""effortIndexAt\([^\n]*, rtl\)""").findAll(rail).count() == 3)
        assertTrue("rail is adjustable by TalkBack", rail.contains("setProgress") && rail.contains("progressBarRangeInfo"))
        assertFalse("rail is one slider, not per-step radio buttons", rail.contains("Role.RadioButton"))
        val sheet = functionBody(sheets, "internal fun ComposerModelPickerSheet(")
        assertTrue("finish always dismisses, even when the commit fails", Regex("""committedSelection\(\)\?\.let\(onSelect\)\s*\n\s*onDismiss\(\)""").containsMatchIn(sheet))
        assertTrue(
            "Back hides first and always finishes after hide",
            sheet.contains("closeAnimated()") &&
                Regex("""try\s*\{\s*sheetState\.hide\(\)\s*\}\s*finally\s*\{\s*finish\(\)\s*\}""").containsMatchIn(sheet),
        )
        // internal since lane A9's NewTaskThreadSettings route hosts it.
        val stageOne = functionBody(sheets, "internal fun PickerEffortStage(")
        assertTrue("Stage 1 scrolls in short windows", stageOne.contains("verticalScroll("))
    }

    private fun channel(value: Float): Double {
        val c = value.toDouble()
        return if (c <= 0.04045) c / 12.92 else Math.pow((c + 0.055) / 1.055, 2.4)
    }

    private fun luminance(color: Color): Double =
        0.2126 * channel(color.red) + 0.7152 * channel(color.green) + 0.0722 * channel(color.blue)

    private fun contrast(a: Color, b: Color): Double {
        val la = luminance(a)
        val lb = luminance(b)
        return (maxOf(la, lb) + 0.05) / (minOf(la, lb) + 0.05)
    }

    private fun source(name: String): String {
        val relative = "src/main/java/si/goat/mobile/features/threads/detail/" + name
        val file = listOf(File(relative), File("app/" + relative), File("apps/mobile-android/app/" + relative))
            .firstOrNull { it.isFile } ?: error("missing " + relative)
        return file.readText()
    }

    private fun functionBody(text: String, signature: String): String {
        val start = text.indexOf(signature)
        assertTrue("missing " + signature, start >= 0)
        val next = Regex("""\n(@Composable|internal |private |@OptIn)""").find(text, start + signature.length)
        return text.substring(start, next?.range?.first ?: text.length)
    }
}
