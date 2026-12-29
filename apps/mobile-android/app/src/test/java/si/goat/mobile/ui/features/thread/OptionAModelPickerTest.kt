package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerProviderGlyph
import si.goat.mobile.features.threads.detail.ComposerProviderMarks
import si.goat.mobile.features.threads.detail.ModelPickerStage
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PersistenceSource
import si.goat.mobile.features.threads.detail.composerChipIndicators
import si.goat.mobile.features.threads.detail.composerProviderGlyph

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
}
